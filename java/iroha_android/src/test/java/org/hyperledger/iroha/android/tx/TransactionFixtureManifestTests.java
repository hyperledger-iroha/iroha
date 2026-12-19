package org.hyperledger.iroha.android.tx;

import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.Set;
import java.util.regex.Pattern;
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters;
import org.bouncycastle.crypto.signers.Ed25519Signer;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.crypto.Blake2b;
import org.hyperledger.iroha.android.model.ContractInvocation;
import org.hyperledger.iroha.android.model.ExecutableBatchItem;
import org.hyperledger.iroha.android.model.InstructionBox;
import org.hyperledger.iroha.android.model.NetworkId;
import org.hyperledger.iroha.android.model.TransactionPayload;
import org.hyperledger.iroha.android.norito.NoritoJavaCodecAdapter;
import org.hyperledger.iroha.sdk.tx.norito.SignedTransactionEncoder;
import org.hyperledger.iroha.android.testing.SimpleJson;
import org.hyperledger.iroha.android.util.HashLiteral;
import org.hyperledger.iroha.norito.NoritoAdapters;
import org.hyperledger.iroha.norito.NoritoCodec;
import org.hyperledger.iroha.norito.NoritoDecoder;
import org.hyperledger.iroha.norito.NoritoEncoder;
import org.hyperledger.iroha.norito.NoritoHeader;
import org.hyperledger.iroha.norito.TypeAdapter;
import org.hyperledger.iroha.norito.Varint;
import org.junit.Test;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;
import org.hyperledger.iroha.sdk.tx.SignedTransaction;
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher;
import org.hyperledger.iroha.sdk.tx.norito.AuthorityWitnessCodec;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

/**
 * Validates the Norito fixture manifest emitted by the canonical Rust owner, {@code cargo run -p
 * xtask --features dev-tools --bin xtask -- norito-rpc-fixtures --output-root
 * &lt;absent-absolute-external-root&gt;}.
 *
 * <p>The manifest advertises deterministic hashes, base64 payloads, and encoded blob lengths used
 * by downstream Android fixtures. This test ensures the entries stay in sync with the checked-in
 * {@code transaction_payloads.json} file and the generated {@code *.norito} blobs.
 */
public final class TransactionFixtureManifestTests {

  private static final Pattern HEX_64 = Pattern.compile("^[0-9a-fA-F]{64}$");
  private static final Pattern FIXTURE_NAME = Pattern.compile("^[a-z0-9][a-z0-9_-]*$");
  private static final String HASH_ALGORITHM = "BLAKE2B-256";
  private static final String SIGNED_SCHEMA = "iroha.transaction.SignedTransaction.v1";
  private static final String TRANSACTION_PAYLOAD_TYPE =
      "iroha_data_model::transaction::signed::model::TransactionPayload";
  private static final String SIGNED_TRANSACTION_TYPE =
      "iroha_data_model::transaction::signed::model::SignedTransaction";
  private static final Set<String> MANIFEST_FIELDS = fieldSet("fixtures");
  private static final Set<String> FIXTURE_FIELDS =
      fieldSet(
          "name",
          "authority",
          "network_id",
          "creation_time_ms",
          "encoded_file",
          "encoded_len",
          "signed_len",
          "payload_base64",
          "payload_hash",
          "signed_base64",
          "signed_hash",
          "nonce",
          "time_to_live_ms");
  private static final byte VERSION_BYTE = 0x01;
  private static final NoritoJavaCodecAdapter PAYLOAD_CODEC = new NoritoJavaCodecAdapter(org.hyperledger.iroha.android.address.AccountAddress.DEFAULT_I105_DISCRIMINANT);
  private static final TypeAdapter<String> STRING_ADAPTER = NoritoAdapters.stringAdapter();
  private static final TypeAdapter<String> JSON_ADAPTER = new JsonAdapter();
  private static final TypeAdapter<Long> UINT64_ADAPTER = NoritoAdapters.uint(64);
  private static final TypeAdapter<Long> UINT32_ADAPTER = NoritoAdapters.uint(32);
  private static final TypeAdapter<Long> UINT8_ADAPTER = NoritoAdapters.uint(8);
  private static final TypeAdapter<Long> UINT16_ADAPTER = NoritoAdapters.uint(16);
  private static final TypeAdapter<Optional<Long>> TTL_ADAPTER =
      NoritoAdapters.option(NoritoAdapters.uint(64));
  private static final TypeAdapter<Optional<Long>> NONCE_ADAPTER =
      NoritoAdapters.option(NoritoAdapters.uint(32));
  private static final TypeAdapter<byte[]> BYTE_VECTOR_ADAPTER = NoritoAdapters.byteVecAdapter();
  private static final TypeAdapter<byte[]> RAW_BYTE_VECTOR_ADAPTER =
      NoritoAdapters.rawByteVecAdapter();
  private static final TypeAdapter<byte[]> FIXED_HASH_ADAPTER = NoritoAdapters.fixedBytes(32);
  private static final TypeAdapter<byte[]> CONTRACT_ARGUMENT_RECORD_ADAPTER =
      new ContractArgumentRecordEnvelopeAdapter();
  private static final TypeAdapter<Optional<byte[]>> OPTIONAL_CONTRACT_ARGUMENT_RECORD_ADAPTER =
      NoritoAdapters.option(CONTRACT_ARGUMENT_RECORD_ADAPTER);
  private static final TypeAdapter<InstructionEnvelope> INSTRUCTION_ENVELOPE_ADAPTER =
      new InstructionEnvelopeAdapter();
  private static final TypeAdapter<List<InstructionEnvelope>> INSTRUCTION_LIST_ADAPTER =
      NoritoAdapters.sequence(INSTRUCTION_ENVELOPE_ADAPTER);
  private static final TypeAdapter<ContractInvocationEnvelope> CONTRACT_INVOCATION_ADAPTER =
      new ContractInvocationEnvelopeAdapter();
  private static final TypeAdapter<List<ExecutableBatchItemEnvelope>> EXECUTABLE_BATCH_ADAPTER =
      NoritoAdapters.sequence(new ExecutableBatchItemEnvelopeAdapter());
  private static final TypeAdapter<List<MetadataEntry>> METADATA_ENTRY_LIST_ADAPTER =
      NoritoAdapters.sequence(new MetadataEntryAdapter());
  private static final TypeAdapter<AccountAddress.MultisigMemberPayload> MULTISIG_MEMBER_ADAPTER =
      new MultisigMemberPayloadAdapter();
  private static final TypeAdapter<List<AccountAddress.MultisigMemberPayload>>
      MULTISIG_MEMBER_LIST_ADAPTER = NoritoAdapters.sequence(MULTISIG_MEMBER_ADAPTER);
  private static final TypeAdapter<AccountAddress.MultisigPolicyPayload> MULTISIG_POLICY_ADAPTER =
      new MultisigPolicyPayloadAdapter();
  private static int canonicalChecked = 0;

  @Test
  public void validateManifest() throws Exception {
    runValidation();
  }

  @Test
  public void validateManifestUsesClosedSchema() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    assertManifestShape(manifest, manifestPath);
    assertEquals(MANIFEST_FIELDS, manifest.keySet());
  }

  @Test
  public void rejectLegacyManifestRootFields() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    for (final String legacyField : Arrays.asList("schema", "signing_key")) {
      final Map<String, Object> mutated = new LinkedHashMap<>(manifest);
      mutated.put(legacyField, Collections.emptyMap());
      assertManifestShapeRejected(mutated, manifestPath, legacyField);
    }
  }

  @Test
  public void rejectMissingAndUnexpectedManifestFields() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);

    final Map<String, Object> missingRoot = new LinkedHashMap<>(manifest);
    missingRoot.remove("fixtures");
    assertManifestShapeRejected(missingRoot, manifestPath, "missing=[fixtures]");

    final Map<String, Object> unexpectedRoot = new LinkedHashMap<>(manifest);
    unexpectedRoot.put("unexpected", true);
    assertManifestShapeRejected(unexpectedRoot, manifestPath, "unexpected=[unexpected]");

    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    final Map<String, Object> missingFixture =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    missingFixture.remove("signed_hash");
    final Map<String, Object> missingFixtureManifest = new LinkedHashMap<>(manifest);
    final List<Object> missingFixtureEntries = new ArrayList<>(fixtures);
    missingFixtureEntries.set(0, missingFixture);
    missingFixtureManifest.put("fixtures", missingFixtureEntries);
    assertManifestShapeRejected(missingFixtureManifest, manifestPath, "missing=[signed_hash]");

    final Map<String, Object> unexpectedFixture =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    unexpectedFixture.put("encoded", unexpectedFixture.get("payload_base64"));
    final Map<String, Object> unexpectedFixtureManifest = new LinkedHashMap<>(manifest);
    final List<Object> unexpectedFixtureEntries = new ArrayList<>(fixtures);
    unexpectedFixtureEntries.set(0, unexpectedFixture);
    unexpectedFixtureManifest.put("fixtures", unexpectedFixtureEntries);
    assertManifestShapeRejected(unexpectedFixtureManifest, manifestPath, "unexpected=[encoded]");

    final Map<String, Object> legacyChainFixture =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    legacyChainFixture.put("chain", "legacy");
    final Map<String, Object> legacyChainManifest = new LinkedHashMap<>(manifest);
    final List<Object> legacyChainEntries = new ArrayList<>(fixtures);
    legacyChainEntries.set(0, legacyChainFixture);
    legacyChainManifest.put("fixtures", legacyChainEntries);
    assertManifestShapeRejected(legacyChainManifest, manifestPath, "unexpected=[chain]");
  }

  @Test
  public void transactionFixtureManifestRejectsLegacyChainKeys() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    for (final String legacyField : Arrays.asList("chain", "chainId", "chain_id")) {
      final Map<String, Object> legacyFixture =
          new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
      legacyFixture.put(legacyField, "legacy");
      final Map<String, Object> mutatedManifest = new LinkedHashMap<>(manifest);
      final List<Object> mutatedEntries = new ArrayList<>(fixtures);
      mutatedEntries.set(0, legacyFixture);
      mutatedManifest.put("fixtures", mutatedEntries);
      assertManifestShapeRejected(
          mutatedManifest, manifestPath, "unexpected=[" + legacyField + "]");
    }
  }

  @Test
  public void rejectNonCanonicalNetworkIdentity() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    final Map<String, Object> nonCanonical =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    final String networkId =
        requireString(nonCanonical.get("network_id"), "fixture.network_id");
    nonCanonical.put("network_id", networkId.toLowerCase(java.util.Locale.ROOT));
    assertFixtureMutationRejected(
        manifest,
        fixtures,
        nonCanonical,
        manifestPath,
        "exact canonical hash encoding");
  }

  @Test
  public void rejectDuplicateJsonObjectKeys() {
    for (final String json :
        Arrays.asList(
            "{\"fixtures\":[],\"fixtures\":[]}",
            "{\"fixtures\":[{\"name\":\"alpha\",\"name\":\"beta\"}]}")) {
      try {
        SimpleJson.parse(json);
        fail("Duplicate JSON object keys must fail closed");
      } catch (final IllegalStateException expected) {
        assertTrue(expected.getMessage().contains("Duplicate JSON object key"));
      }
    }
  }

  @Test
  public void rejectRenamedEncodedFile() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    final Map<String, Object> renamed =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    renamed.put("encoded_file", "renamed.norito");
    assertFixtureMutationRejected(manifest, fixtures, renamed, manifestPath, "must be exactly");
  }

  @Test
  public void rejectEncodedFilePathTraversal() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    final Map<String, Object> original = asMap(fixtures.get(0), "fixture");
    final String name = requireString(original.get("name"), "fixture.name");
    for (final String encodedFile :
        Arrays.asList("../" + name + ".norito", "nested/" + name + ".norito")) {
      final Map<String, Object> traversing = new LinkedHashMap<>(original);
      traversing.put("encoded_file", encodedFile);
      assertFixtureMutationRejected(
          manifest, fixtures, traversing, manifestPath, "must be exactly");
    }

    final Map<String, Object> unsafeName = new LinkedHashMap<>(original);
    unsafeName.put("name", "../escape");
    unsafeName.put("encoded_file", "../escape.norito");
    assertFixtureMutationRejected(
        manifest, fixtures, unsafeName, manifestPath, "portable lowercase identifier");
  }

  @Test
  public void manifestLoaderRequiresPositiveIntegerTtl() {
    final Map<String, Object> fixture = new LinkedHashMap<>();
    fixture.put("time_to_live_ms", 100_000L);
    assertEquals(
        100_000L,
        requirePositiveInteger(
            fixture, "time_to_live_ms", "fixture.time_to_live_ms"));

    fixture.remove("time_to_live_ms");
    assertRejectsTtl(fixture, "missing TTL");
    for (Object invalid :
        Arrays.asList(null, 0L, -1L, true, false, 1.0d, "100000")) {
      fixture.put("time_to_live_ms", invalid);
      assertRejectsTtl(fixture, "invalid TTL: " + invalid);
    }
  }

  @Test
  public void rejectDuplicateFixtureNames() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = new ArrayList<>(asList(manifest.get("fixtures"), "fixtures"));
    fixtures.add(fixtures.get(0));
    try {
      assertUniqueFixtureIdentities(fixtures);
      throw new AssertionError("Duplicate fixture names must fail closed");
    } catch (IllegalStateException expected) {
      assertTrue(expected.getMessage().contains("Duplicate fixture name"));
    }
  }

  @Test
  public void rejectRenamedClonedFixturePayloads() throws Exception {
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    final List<Object> fixtures = new ArrayList<>(asList(manifest.get("fixtures"), "fixtures"));
    final Map<String, Object> clone =
        new LinkedHashMap<>(asMap(fixtures.get(0), "fixture"));
    clone.put("name", "renamed-clone");
    clone.put("encoded_file", "renamed-clone.norito");
    fixtures.add(clone);
    try {
      assertUniqueFixtureIdentities(fixtures);
      throw new AssertionError("Renamed cloned fixture payloads must fail closed");
    } catch (IllegalStateException expected) {
      assertTrue(expected.getMessage().contains("Duplicate fixture payload_hash"));
    }
  }

  @Test
  public void rejectInvalidAndNonCanonicalBase64() {
    for (final String malformed :
        Arrays.asList("YQ!!", "Y Q==", "YQ=", "YQ===", "YR==")) {
      try {
        decodeBase64(malformed, "adversarial.fixture");
        throw new AssertionError("Malformed base64 must fail closed: " + malformed);
      } catch (IllegalStateException expected) {
        assertTrue(expected.getMessage().contains("base64"));
      }
    }
  }

  @Test
  public void independentlyDecodesMixedBatchItemVariants() throws Exception {
    TransactionPayloadFixtures.Fixture mixed = null;
    for (final TransactionPayloadFixtures.Fixture fixture :
        TransactionPayloadFixtures.load(TransactionPayloadFixtures.resolveFixturePath())) {
      if ("mixed_executable_batch".equals(fixture.name())) {
        mixed = fixture;
        break;
      }
    }
    if (mixed == null) {
      throw new AssertionError("mixed_executable_batch fixture is missing");
    }

    final TransactionPayload payload = mixed.toPayload();
    final byte[] encoded = PAYLOAD_CODEC.encodeTransaction(payload);
    final RawPayload raw = decodePayloadRaw(mixed.name(), encoded);
    assertTrue("expected independently decoded Batch tag 4", raw.executable().isBatch());
    final List<ExecutableBatchItemEnvelope> rawItems = raw.executable().batchItems();
    assertEquals("mixed batch item count", 3, rawItems.size());
    assertTrue("batch item tag 0 must decode as Instruction", rawItems.get(0).isInstruction());
    assertTrue("batch item tag 1 must decode as ContractCall", rawItems.get(1).isContractCall());
    assertTrue("batch item tag 0 must preserve order", rawItems.get(2).isInstruction());
    assertBatchPayloadsMatch(
        mixed.name(), rawItems, payload.executable().batchItems());
  }

  public static void main(final String[] args) throws Exception {
    runValidation();
  }

  private static void runValidation() throws Exception {
    canonicalChecked = 0;
    final Path manifestPath = resolveFixturePath("transaction_fixtures.manifest.json");
    final Map<String, Object> manifest = loadManifest(manifestPath);
    assertManifestShape(manifest, manifestPath);

    final Object fixturesValue = manifest.get("fixtures");
    final List<Object> fixtures = asList(fixturesValue, "fixtures");
    if (fixtures.isEmpty()) {
      throw new IllegalStateException("Manifest must contain at least one fixture");
    }
    assertUniqueFixtureIdentities(fixtures);

    // Map fixtures from transaction_payloads.json by name for cross checks.
    final Map<String, TransactionPayloadFixtures.Fixture> payloadFixtures =
        loadPayloadFixtures(manifestPath.getParent());
    final Set<String> manifestNames = new HashSet<>();
    for (final Object entry : fixtures) {
      manifestNames.add(requireString(asMap(entry, "fixture").get("name"), "fixture.name"));
    }
    assertEquals(
        "Manifest and transaction_payloads.json must contain exactly the same fixture names",
        payloadFixtures.keySet(),
        manifestNames);

    for (Object entry : fixtures) {
      validateFixture(entry, manifestPath, payloadFixtures);
    }

    assertEquals(
        "All fixtures must be validated against the canonical SDK codec",
        fixtures.size(),
        canonicalChecked);
    System.out.println("[IrohaAndroid] Transaction fixture manifest tests passed.");
    System.out.println("[IrohaAndroid] Canonical checks: " + canonicalChecked + " checked.");
  }

  private static void assertUniqueFixtureIdentities(final List<Object> fixtures) {
    final Set<String> names = new HashSet<>();
    final Set<String> encodedFiles = new HashSet<>();
    final Set<String> payloadHashes = new HashSet<>();
    final Set<ByteBuffer> payloadBytesValues = new HashSet<>();
    final Set<String> signedHashes = new HashSet<>();
    final Set<ByteBuffer> signedBytesValues = new HashSet<>();
    for (final Object entry : fixtures) {
      final Map<String, Object> map = asMap(entry, "fixture");
      final String name = requireString(map.get("name"), "fixture.name");
      final String encodedFile =
          requireString(map.get("encoded_file"), name + ".encoded_file");
      final String payloadHash =
          requireString(map.get("payload_hash"), name + ".payload_hash");
      final String payloadBase64 =
          requireString(map.get("payload_base64"), name + ".payload_base64");
      final String signedHash =
          requireString(map.get("signed_hash"), name + ".signed_hash");
      final String signedBase64 =
          requireString(map.get("signed_base64"), name + ".signed_base64");
      if (!names.add(name)) {
        throw new IllegalStateException("Duplicate fixture name: " + name);
      }
      if (!encodedFiles.add(encodedFile)) {
        throw new IllegalStateException("Duplicate fixture encoded_file: " + encodedFile);
      }
      if (!payloadHashes.add(payloadHash)) {
        throw new IllegalStateException("Duplicate fixture payload_hash: " + payloadHash);
      }
      final ByteBuffer payloadBytes =
          ByteBuffer.wrap(decodeBase64(payloadBase64, name + ".payload_base64"))
              .asReadOnlyBuffer();
      if (!payloadBytesValues.add(payloadBytes)) {
        throw new IllegalStateException("Duplicate fixture payload bytes: " + name);
      }
      if (!signedHashes.add(signedHash)) {
        throw new IllegalStateException("Duplicate fixture signed_hash: " + signedHash);
      }
      final ByteBuffer signedBytes =
          ByteBuffer.wrap(decodeBase64(signedBase64, name + ".signed_base64"))
              .asReadOnlyBuffer();
      if (!signedBytesValues.add(signedBytes)) {
        throw new IllegalStateException("Duplicate fixture signed bytes: " + name);
      }
    }
  }

  private static void validateFixture(
      final Object entry,
      final Path manifestPath,
      final Map<String, TransactionPayloadFixtures.Fixture> payloadFixtures)
      throws Exception {
    final Map<String, Object> map = asMap(entry, "fixture");
    final String name = requireString(map.get("name"), "fixture.name");
    final String payloadBase64 = requireString(map.get("payload_base64"), name + ".payload_base64");
    final String signedBase64 = requireString(map.get("signed_base64"), name + ".signed_base64");
    final String encodedFile = requireString(map.get("encoded_file"), name + ".encoded_file");

    final long encodedLen = requireNumber(map.get("encoded_len"), name + ".encoded_len");
    final long signedLen = requireNumber(map.get("signed_len"), name + ".signed_len");
    final String networkId =
        requireNetworkId(map.get("network_id"), name + ".network_id");
    final String authority = requireString(map.get("authority"), name + ".authority");
    final long creationTimeMs = requireNumber(map.get("creation_time_ms"), name + ".creation_time_ms");
    final Long ttl =
        requirePositiveInteger(map, "time_to_live_ms", name + ".time_to_live_ms");
    final Long nonce = optionalNumber(map.get("nonce"));
    final String payloadHash = requireString(map.get("payload_hash"), name + ".payload_hash");
    final String signedHash = requireString(map.get("signed_hash"), name + ".signed_hash");

    final Path encodedPath = resolveEncodedPath(manifestPath, name, encodedFile);
    if (Files.isSymbolicLink(encodedPath) || !Files.isRegularFile(encodedPath)) {
      throw new IllegalStateException(name + ": encoded file not found: " + encodedPath);
    }
    final Path fixtureRoot = manifestPath.toAbsolutePath().normalize().getParent().toRealPath();
    final Path realEncodedPath = encodedPath.toRealPath();
    if (!Objects.equals(realEncodedPath.getParent(), fixtureRoot)) {
      throw new IllegalStateException(
          name + ": encoded file must be a direct child of the fixture directory");
    }
    final byte[] encodedBytes = Files.readAllBytes(encodedPath);
    assertEquals(
        name + ": encoded_len mismatch (expected " + encodedLen + ", found " + encodedBytes.length + ")",
        encodedLen,
        encodedBytes.length);
    final String actualBase64 = Base64.getEncoder().encodeToString(encodedBytes);
    assertEquals(
        name + ": payload_base64 does not match encoded file",
        payloadBase64,
        actualBase64);

    // Validate the signed payload looks well-formed base64 and matches the advertised length.
    final byte[] payloadFrameBytes = decodeBase64(payloadBase64, name + ".payload_base64");
    final byte[] signedFrameBytes = decodeBase64(signedBase64, name + ".signed_base64");
    final byte[] payloadBytes =
        decodeCanonicalFrame(name + ".payload", payloadFrameBytes, TRANSACTION_PAYLOAD_TYPE);
    final byte[] signedBytes =
        decodeCanonicalFrame(name + ".signed", signedFrameBytes, SIGNED_TRANSACTION_TYPE);
    assertEquals(
        name + ": signed_len mismatch (expected " + signedLen + ", found " + signedFrameBytes.length + ")",
        signedLen,
        signedFrameBytes.length);

    assertTrue(name + ": payload_hash must be a 64-character hex string",
        HEX_64.matcher(payloadHash).matches());
    assertTrue(name + ": signed_hash must be a 64-character hex string",
        HEX_64.matcher(signedHash).matches());
    final String computedPayloadHash = canonicalHashHex(payloadFrameBytes);
    assertEquals(
        name + ": payload hash mismatch (expected " + payloadHash + ", computed " + computedPayloadHash + ")",
        payloadHash,
        computedPayloadHash);
    final String computedSignedHash = SignedTransactionHasher.hashCanonicalHex(signedBytes);
    assertEquals(
        name + ": signed hash mismatch (expected " + signedHash + ", computed " + computedSignedHash + ")",
        signedHash,
        computedSignedHash);

    final TransactionPayloadFixtures.Fixture payloadFixture = payloadFixtures.get(name);
    if (payloadFixture == null) {
      throw new IllegalStateException(name + ": transaction_payloads entry is missing");
    }
    assertEquals(
        name + ": manifest payload mismatch vs transaction_payloads entry",
        payloadBase64,
        payloadFixture.payloadBase64());
    final TransactionPayload payload = payloadFixture.toPayload();
    assertEquals(
        name + ": manifest network_id mismatch vs transaction_payloads entry",
        networkId,
        payloadFixture.networkId().literal());
    assertEquals(
        name + ": network_id mismatch vs transaction_payloads payload",
        networkId,
        payload.networkId().literal());
    assertEquals(
        name + ": authority mismatch vs transaction_payloads",
        normalizeAuthority(authority),
        normalizeAuthority(payload.authority()));
    assertEquals(
        name + ": creation_time_ms mismatch vs transaction_payloads",
        creationTimeMs,
        payloadFixture.creationTimeMs());
    assertTrue(
        name + ": TTL mismatch vs transaction_payloads",
        optionalLongEquals(payload.timeToLiveMs(), ttl));
    assertTrue(
        name + ": nonce mismatch vs transaction_payloads",
        optionalLongEquals(payload.nonce(), nonce));

    validateCanonicalCodec(
        name,
        payloadBytes,
        signedBytes,
        networkId,
        authority,
        creationTimeMs,
        ttl,
        nonce);
  }

  private static byte[] decodeCanonicalFrame(
      final String name, final byte[] frame, final String typeName) {
    final NoritoHeader.DecodeResult decoded = NoritoHeader.decode(frame, schemaHash(typeName));
    if (decoded.header().compression() != NoritoHeader.COMPRESSION_NONE) {
      throw new IllegalStateException(name + ": compressed fixture frames are not canonical");
    }
    if (decoded.header().flags() != NoritoHeader.COMPACT_LEN) {
      throw new IllegalStateException(name + ": fixture frame does not use the exact canonical flags");
    }
    if (frame.length != NoritoHeader.HEADER_LENGTH + decoded.header().payloadLength()) {
      throw new IllegalStateException(name + ": fixture frame does not use exact zero padding");
    }
    boolean nonzeroSchema = false;
    for (final byte value : decoded.header().schemaHash()) {
      nonzeroSchema |= value != 0;
    }
    if (!nonzeroSchema) {
      throw new IllegalStateException(name + ": all-zero schema hashes are forbidden");
    }
    decoded.header().validateChecksum(decoded.payload());
    try {
      NoritoHeader.decode(decoded.payload(), null);
      throw new IllegalStateException(name + ": bare fixture payload was accepted as a frame");
    } catch (final IllegalArgumentException expected) {
      // Bare codec bytes are intentionally not a supported fixture transport.
    }
    return decoded.payload();
  }

  private static byte[] schemaHash(final String typeName) {
    try {
      final MessageDigest digest = MessageDigest.getInstance("SHA-256");
      digest.update("norito:v1:type-name\0".getBytes(StandardCharsets.UTF_8));
      return Arrays.copyOf(digest.digest(typeName.getBytes(StandardCharsets.UTF_8)), 16);
    } catch (final NoSuchAlgorithmException ex) {
      throw new IllegalStateException("SHA-256 is required for Norito schema identities", ex);
    }
  }

  private static byte[] decodeBase64(final String value, final String fieldName) {
    try {
      final byte[] decoded = Base64.getDecoder().decode(value);
      if (!Base64.getEncoder().encodeToString(decoded).equals(value)) {
        throw new IllegalStateException(fieldName + " is not canonical base64");
      }
      return decoded;
    } catch (final IllegalArgumentException ex) {
      throw new IllegalStateException(fieldName + " is not valid base64", ex);
    }
  }

  private static final class PublicKeyPayload {
    private final int curveId;
    private final byte[] keyBytes;

    private PublicKeyPayload(final int curveId, final byte[] keyBytes) {
      this.curveId = curveId;
      this.keyBytes = keyBytes;
    }
  }

  private static String canonicalHashHex(final byte[] data) {
    final byte[] digest = canonicalHashBytes(data);
    final StringBuilder builder = new StringBuilder(digest.length * 2);
    for (byte b : digest) {
      builder.append(String.format("%02x", b));
    }
    return builder.toString();
  }

  private static byte[] canonicalHashBytes(final byte[] data) {
    byte[] digest;
    try {
      final MessageDigest md = MessageDigest.getInstance(HASH_ALGORITHM);
      digest = md.digest(data);
    } catch (final NoSuchAlgorithmException ex) {
      digest = Blake2b.digest(data);
    }
    digest[digest.length - 1] |= 1;
    return digest;
  }

  private static Map<String, Object> loadManifest(final Path manifestPath) throws Exception {
    final String json = new String(Files.readAllBytes(manifestPath), StandardCharsets.UTF_8);
    final Map<String, Object> manifest = asMap(SimpleJson.parse(json), "manifest");
    assertManifestShape(manifest, manifestPath);
    return manifest;
  }

  private static void assertManifestShape(
      final Map<String, Object> manifest, final Path manifestPath) {
    requireExactFields(manifest, MANIFEST_FIELDS, "manifest");
    final List<Object> fixtures = asList(manifest.get("fixtures"), "fixtures");
    if (fixtures.isEmpty()) {
      throw new IllegalStateException("Manifest must contain at least one fixture");
    }
    for (int index = 0; index < fixtures.size(); index++) {
      final String field = "fixtures[" + index + "]";
      final Map<String, Object> fixture = asMap(fixtures.get(index), field);
      requireExactFields(fixture, FIXTURE_FIELDS, field);
      final String name = requireString(fixture.get("name"), field + ".name");
      requireNetworkId(fixture.get("network_id"), field + ".network_id");
      final String encodedFile =
          requireString(fixture.get("encoded_file"), field + ".encoded_file");
      resolveEncodedPath(manifestPath, name, encodedFile);
    }
  }

  private static void assertManifestShapeRejected(
      final Map<String, Object> manifest,
      final Path manifestPath,
      final String expectedMessage) {
    try {
      assertManifestShape(manifest, manifestPath);
      fail("Invalid manifest shape must fail closed");
    } catch (final IllegalStateException expected) {
      assertTrue(
          "Unexpected validation error: " + expected.getMessage(),
          expected.getMessage().contains(expectedMessage));
    }
  }

  private static void assertFixtureMutationRejected(
      final Map<String, Object> manifest,
      final List<Object> fixtures,
      final Map<String, Object> mutatedFixture,
      final Path manifestPath,
      final String expectedMessage) {
    final Map<String, Object> mutatedManifest = new LinkedHashMap<>(manifest);
    final List<Object> mutatedFixtures = new ArrayList<>(fixtures);
    mutatedFixtures.set(0, mutatedFixture);
    mutatedManifest.put("fixtures", mutatedFixtures);
    assertManifestShapeRejected(mutatedManifest, manifestPath, expectedMessage);
  }

  private static Set<String> fieldSet(final String... fields) {
    return Collections.unmodifiableSet(new LinkedHashSet<>(Arrays.asList(fields)));
  }

  private static void requireExactFields(
      final Map<String, Object> object, final Set<String> expected, final String field) {
    if (object.keySet().equals(expected)) {
      return;
    }
    final Set<String> missing = new LinkedHashSet<>(expected);
    missing.removeAll(object.keySet());
    final Set<String> unexpected = new LinkedHashSet<>(object.keySet());
    unexpected.removeAll(expected);
    throw new IllegalStateException(
        field
            + " fields must be exactly "
            + expected
            + " (missing="
            + missing
            + ", unexpected="
            + unexpected
            + ")");
  }

  private static Path resolveEncodedPath(
      final Path manifestPath, final String name, final String encodedFile) {
    if (!FIXTURE_NAME.matcher(name).matches()) {
      throw new IllegalStateException(
          "fixture name must be a portable lowercase identifier: " + name);
    }
    final String expected = name + ".norito";
    if (!expected.equals(encodedFile)) {
      throw new IllegalStateException(
          name
              + ": encoded_file must be exactly '"
              + expected
              + "' (found '"
              + encodedFile
              + "')");
    }
    final Path relative = Paths.get(encodedFile);
    if (relative.isAbsolute()
        || relative.getNameCount() != 1
        || !encodedFile.equals(relative.getFileName().toString())) {
      throw new IllegalStateException(name + ": encoded_file must be a safe direct-child path");
    }
    final Path absoluteManifest = manifestPath.toAbsolutePath().normalize();
    final Path fixtureRoot = absoluteManifest.getParent();
    if (fixtureRoot == null) {
      throw new IllegalStateException("Manifest path must have a parent directory");
    }
    final Path resolved = fixtureRoot.resolve(relative).normalize();
    if (!resolved.startsWith(fixtureRoot) || !Objects.equals(resolved.getParent(), fixtureRoot)) {
      throw new IllegalStateException(name + ": encoded_file escapes the fixture directory");
    }
    return resolved;
  }

  /**
   * The fixture's signing key is the transaction's single-key authority witness, accepted only when
   * it binds the manifest authority ({@code specs/account_id_commitment.md} sections 5.1 and 5.2).
   * An account ID never yields a key.
   */
  private static SigningKey witnessSigningKey(
      final String name, final String authority, final AuthorityWitness witness) {
    if (!(witness instanceof AuthorityWitness.Single)
        || ((AuthorityWitness.Single) witness).algorithm != SigningAlgorithm.ED25519) {
      throw new IllegalStateException(name + ": fixture authority witness must be one Ed25519 key");
    }
    final org.hyperledger.iroha.sdk.address.AccountAddress account;
    try {
      account =
          org.hyperledger.iroha.sdk.address.AccountAddress.fromI105(
              normalizeAuthority(authority), null);
    } catch (final org.hyperledger.iroha.sdk.address.AccountAddressException ex) {
      throw new IllegalStateException(name + ": authority is not a canonical account id", ex);
    }
    if (!witness.binds(account)) {
      throw new IllegalStateException(name + ": authority witness does not bind the authority");
    }
    return new SigningKey(((AuthorityWitness.Single) witness).key());
  }

  private static void verifySignature(
      final String name,
      final SigningKey signingKey,
      final byte[] payloadBytes,
      final byte[] signature) {
    final byte[] publicKey = signingKey.publicKey();
    if (publicKey.length != 32) {
      throw new IllegalStateException(
          name + ": signing key public key must be 32 bytes (found " + publicKey.length + ")");
    }
    if (signature.length != 64) {
      throw new IllegalStateException(
          name + ": signature length mismatch (expected 64, found " + signature.length + ")");
    }
    final byte[] hash = canonicalHashBytes(payloadBytes);
    final Ed25519Signer verifier = new Ed25519Signer();
    verifier.init(false, new Ed25519PublicKeyParameters(publicKey, 0));
    verifier.update(hash, 0, hash.length);
    if (!verifier.verifySignature(signature)) {
      throw new IllegalStateException(name + ": signature verification failed");
    }
  }

  private static void validateCanonicalCodec(
      final String name,
      final byte[] payloadBytes,
      final byte[] signedBytes,
      final String networkId,
      final String authority,
      final long creationTimeMs,
      final Long ttl,
      final Long nonce) {
    final RawPayload raw = decodePayloadRaw(name, payloadBytes);
    assertEquals(
        name + ": network_id mismatch vs payload bytes",
        networkId,
        raw.networkId());
    assertEquals(
        name + ": authority mismatch vs payload bytes",
        normalizeAuthority(authority),
        normalizeAuthority(raw.authority()));
    assertEquals(
        name + ": creation_time_ms mismatch vs payload bytes",
        creationTimeMs,
        raw.creationTimeMs());
    assertTrue(
        name + ": TTL mismatch vs payload bytes",
        optionalLongEquals(raw.timeToLiveMs(), ttl));
    assertTrue(
        name + ": nonce mismatch vs payload bytes",
        optionalLongEquals(raw.nonce(), nonce));
    final TransactionPayload payload;
    try {
      payload = PAYLOAD_CODEC.decodeTransaction(payloadBytes);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to decode payload", ex);
    }
    assertEquals(
        name + ": network_id mismatch vs decoded payload",
        networkId,
        payload.networkId().literal());
    assertEquals(
        name + ": authority mismatch vs decoded payload",
        normalizeAuthority(authority),
        normalizeAuthority(payload.authority()));
    assertEquals(
        name + ": creation_time_ms mismatch vs decoded payload",
        creationTimeMs,
        payload.creationTimeMs());
    assertTrue(
        name + ": TTL mismatch vs decoded payload",
        optionalLongEquals(payload.timeToLiveMs(), ttl));
    assertTrue(
        name + ": nonce mismatch vs decoded payload",
        optionalLongEquals(payload.nonce(), nonce));
    if (raw.executable().isIvm()) {
      assertTrue(name + ": executable type mismatch", payload.executable().isIvm());
      assertArrayEquals(
          name + ": IVM bytes mismatch vs decoded payload",
          raw.executable().ivmBytes(),
          payload.executable().ivmBytes());
    } else if (raw.executable().isInstructions()) {
      assertTrue(name + ": executable type mismatch", payload.executable().isInstructions());
      assertInstructionPayloadsMatch(
          name,
          raw.executable().instructions(),
          payload.executable().instructions());
    } else if (raw.executable().isContractCall()) {
      assertTrue(name + ": executable type mismatch", payload.executable().isContractCall());
      assertContractInvocationMatches(
          name,
          raw.executable().contractInvocation(),
          payload.executable().contractInvocation());
    } else if (raw.executable().isBatch()) {
      assertTrue(name + ": executable type mismatch", payload.executable().isBatch());
      assertBatchPayloadsMatch(
          name,
          raw.executable().batchItems(),
          payload.executable().batchItems());
    } else {
      throw new IllegalStateException(name + ": unknown independently decoded executable type");
    }
    final byte[] reencoded;
    try {
      reencoded = PAYLOAD_CODEC.encodeTransaction(payload);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to re-encode payload", ex);
    }
    assertArrayEquals(
        name + ": payload bytes differ after Android re-encoding",
        payloadBytes,
        reencoded);

    final SignedParts signedParts = decodeSignedParts(name, signedBytes);
    assertArrayEquals(
        name + ": signed payload mismatch vs manifest payload bytes",
        payloadBytes,
        signedParts.payloadBytes());
    final SigningKey signingKey =
        witnessSigningKey(name, authority, signedParts.authorityWitness());
    verifySignature(name, signingKey, payloadBytes, signedParts.signature());
    final SignedTransaction signed =
        new SignedTransaction(
            payloadBytes, signedParts.signature(), signedParts.authorityWitness(), SIGNED_SCHEMA);
    final byte[] encodedSigned;
    try {
      encodedSigned = SignedTransactionEncoder.encode(signed);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to encode signed transaction", ex);
    }
    assertArrayEquals(
        name + ": signed bytes differ after Android re-encoding",
        signedBytes,
        encodedSigned);

    final byte[] versioned;
    try {
      versioned = SignedTransactionEncoder.encodeVersioned(signed);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to encode versioned signed transaction", ex);
    }
    assertEquals(
        name + ": versioned length mismatch",
        signedBytes.length + 1,
        versioned.length);
    assertEquals(name + ": versioned prefix mismatch", VERSION_BYTE, versioned[0]);
    assertArrayEquals(
        name + ": versioned payload mismatch",
        signedBytes,
        Arrays.copyOfRange(versioned, 1, versioned.length));
    final SignedTransaction decodedSigned;
    try {
      decodedSigned = SignedTransactionEncoder.decode(signedBytes);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to decode signed transaction", ex);
    }
    assertArrayEquals(
        name + ": decoded signed payload mismatch",
        payloadBytes,
        decodedSigned.encodedPayload());
    assertArrayEquals(
        name + ": decoded signature mismatch",
        signedParts.signature(),
        decodedSigned.signature());
    try {
      assertArrayEquals(
          name + ": decoded signed transaction re-encoding drift",
          signedBytes,
          SignedTransactionEncoder.encode(decodedSigned));
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to re-encode decoded signed transaction", ex);
    }
    final SignedTransaction decodedVersioned;
    try {
      decodedVersioned = SignedTransactionEncoder.decodeVersioned(versioned);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": failed to decode versioned signed transaction", ex);
    }
    assertArrayEquals(
        name + ": decoded versioned payload mismatch",
        payloadBytes,
        decodedVersioned.encodedPayload());
    assertArrayEquals(
        name + ": decoded versioned signature mismatch",
        signedParts.signature(),
        decodedVersioned.signature());

    canonicalChecked++;
  }

  private static SignedParts decodeSignedParts(final String name, final byte[] signedBytes) {
    final NoritoDecoder decoder = canonicalDecoder(signedBytes);
    final byte[] signatureField = readField(decoder, name + ".signed.signature");
    final byte[] payloadField = readField(decoder, name + ".signed.payload");
    final byte[] multisigField = readField(decoder, name + ".signed.multisig_signatures");
    final byte[] witnessField = readField(decoder, name + ".signed.authority_witness");
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(name + ": signed transaction payload has trailing bytes");
    }
    final byte[] signature = decodeSignature(name, signatureField);
    if (decodeOptionField(name + ".signed.multisig_signatures", multisigField).isPresent()) {
      throw new IllegalStateException(name + ": fixture transactions carry no multisig bundle");
    }
    final AuthorityWitness witness;
    try {
      witness = AuthorityWitnessCodec.decode(witnessField);
    } catch (final Exception ex) {
      throw new IllegalStateException(name + ": invalid authority witness", ex);
    }
    return new SignedParts(signature, payloadField, witness);
  }

  private static byte[] decodeSignature(final String name, final byte[] signatureField) {
    final NoritoDecoder fieldDecoder = canonicalDecoder(signatureField);
    final byte[] inner = readField(fieldDecoder, name + ".signed.signature.inner");
    if (fieldDecoder.remaining() != 0) {
      throw new IllegalStateException(name + ": signature field has trailing bytes");
    }
    final NoritoDecoder decoder = canonicalDecoder(inner);
    final byte[] signature = BYTE_VECTOR_ADAPTER.decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(name + ": signature payload has trailing bytes");
    }
    return signature;
  }

  private static Optional<byte[]> decodeOptionField(final String name, final byte[] fieldBytes) {
    final NoritoDecoder decoder = canonicalDecoder(fieldBytes);
    final int tag = decoder.readByte();
    if (tag == 0) {
      if (decoder.remaining() != 0) {
        throw new IllegalStateException(name + ": Option::None has trailing bytes");
      }
      return Optional.empty();
    }
    if (tag != 1) {
      throw new IllegalStateException(name + ": invalid Option tag " + tag);
    }
    final long length = decoder.readLength(decoder.compactLenActive());
    if (length > Integer.MAX_VALUE) {
      throw new IllegalStateException(name + ": Option payload too large");
    }
    final byte[] payload = decoder.readBytes((int) length);
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(name + ": Option payload has trailing bytes");
    }
    return Optional.of(payload);
  }

  private static byte[] readField(final NoritoDecoder decoder, final String field) {
    final boolean compact = decoder.compactLenActive();
    final long length = decoder.readLength(compact);
    if (length > Integer.MAX_VALUE) {
      throw new IllegalStateException(field + " length too large: " + length);
    }
    return decoder.readBytes((int) length);
  }

  private static <T> void encodeSizedField(
      final NoritoEncoder encoder, final TypeAdapter<T> adapter, final T value) {
    final NoritoEncoder child = encoder.childEncoder();
    adapter.encode(child, value);
    final byte[] payload = child.toByteArray();
    final boolean compact = (encoder.flags() & NoritoHeader.COMPACT_LEN) != 0;
    encoder.writeLength(payload.length, compact);
    encoder.writeBytes(payload);
  }

  private static <T> T decodeSizedField(
      final NoritoDecoder decoder, final TypeAdapter<T> adapter, final String field) {
    final byte[] payload = readField(decoder, field);
    return decodeFieldPayload(payload, adapter, field);
  }

  private static NoritoDecoder canonicalDecoder(final byte[] payload) {
    return new NoritoDecoder(payload, NoritoCodec.DEFAULT_FLAGS);
  }

  private static byte[] decodeIvmBytecode(final String name, final byte[] payload) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final byte[] inner =
        readField(decoder, name + ".payload.executable.ivm.bytes");
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(name + ": executable ivm has trailing bytes");
    }
    return decodeFieldPayload(inner, RAW_BYTE_VECTOR_ADAPTER, name + ".payload.executable.ivm.bytes");
  }

  private static RawPayload decodePayloadRaw(final String name, final byte[] payloadBytes) {
    final NoritoDecoder decoder = canonicalDecoder(payloadBytes);
    final byte[] networkIdField = readField(decoder, name + ".payload.network_id");
    final byte[] authorityField = readField(decoder, name + ".payload.authority");
    final byte[] creationField = readField(decoder, name + ".payload.creation_time_ms");
    final byte[] executableField = readField(decoder, name + ".payload.executable");
    final byte[] ttlField = readField(decoder, name + ".payload.time_to_live_ms");
    final byte[] nonceField = readField(decoder, name + ".payload.nonce");
    final byte[] feePaymentField = readField(decoder, name + ".payload.fee_payment");
    final byte[] metadataField = readField(decoder, name + ".payload.metadata");
    final byte[] attachmentsField = readField(decoder, name + ".payload.attachments");
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(name + ": payload has trailing bytes");
    }
    final NoritoDecoder transactionDomainDecoder = canonicalDecoder(networkIdField);
    final long transactionDomainTag = UINT32_ADAPTER.decode(transactionDomainDecoder);
    if (transactionDomainTag != 0L) {
      throw new IllegalStateException(
          name + ": ordinary fixture must use TransactionDomain::Network");
    }
    final byte[] networkIdPayload =
        readField(transactionDomainDecoder, name + ".payload.network_id.value");
    if (transactionDomainDecoder.remaining() != 0) {
      throw new IllegalStateException(name + ": transaction domain has trailing bytes");
    }
    final byte[] networkIdBytes =
        decodeFieldPayload(
            networkIdPayload,
            FIXED_HASH_ADAPTER,
            name + ".payload.network_id.value");
    if ((networkIdBytes[networkIdBytes.length - 1] & 1) != 1) {
      throw new IllegalStateException(name + ": payload network_id hash marker bit must be set");
    }
    final String networkId = HashLiteral.canonicalize(networkIdBytes);
    final String authority = decodeAuthorityField(authorityField, name + ".payload.authority");
    final long creationTimeMs =
        decodeFieldPayload(creationField, UINT64_ADAPTER, name + ".payload.creation_time_ms");
    final ExecutableEnvelope executable =
        decodeExecutableEnvelope(name, executableField);
    final Optional<Long> ttl =
        decodeFieldPayload(ttlField, TTL_ADAPTER, name + ".payload.time_to_live_ms");
    final Optional<Long> nonce =
        decodeFieldPayload(nonceField, NONCE_ADAPTER, name + ".payload.nonce");
    if (feePaymentField.length == 0) {
      throw new IllegalStateException(name + ": payload fee_payment must not be empty");
    }
    validateMetadataField(metadataField, name + ".payload.metadata");
    decodeOptionField(name + ".payload.attachments", attachmentsField);
    return new RawPayload(networkId, authority, creationTimeMs, ttl, nonce, executable);
  }

  private static ExecutableEnvelope decodeExecutableEnvelope(
      final String name,
      final byte[] executableField) {
    final NoritoDecoder decoder = canonicalDecoder(executableField);
    final long tag = UINT32_ADAPTER.decode(decoder);
    if (tag == 2L) {
      final byte[] bytecodeField =
          readField(decoder, name + ".payload.executable.ivm");
      final byte[] ivmBytes = decodeIvmBytecode(name, bytecodeField);
      if (decoder.remaining() != 0) {
        throw new IllegalStateException(name + ": executable has trailing bytes");
      }
      return ExecutableEnvelope.forIvm(ivmBytes);
    }
    if (tag == 0L) {
      final byte[] instructionsField =
          readField(decoder, name + ".payload.executable.instructions");
      final List<InstructionEnvelope> instructions =
          decodeInstructionEnvelopes(instructionsField, name + ".payload.executable.instructions");
      if (decoder.remaining() != 0) {
        throw new IllegalStateException(name + ": executable has trailing bytes");
      }
      return ExecutableEnvelope.forInstructions(instructions);
    }
    if (tag == 1L) {
      final ContractInvocationEnvelope invocation =
          decodeSizedField(
              decoder,
              CONTRACT_INVOCATION_ADAPTER,
              name + ".payload.executable.contract_call");
      if (decoder.remaining() != 0) {
        throw new IllegalStateException(name + ": executable has trailing bytes");
      }
      return ExecutableEnvelope.forContractCall(invocation);
    }
    if (tag == 4L) {
      final List<ExecutableBatchItemEnvelope> items =
          decodeSizedField(
              decoder,
              EXECUTABLE_BATCH_ADAPTER,
              name + ".payload.executable.batch");
      if (decoder.remaining() != 0) {
        throw new IllegalStateException(name + ": executable has trailing bytes");
      }
      return ExecutableEnvelope.forBatch(items);
    }
    throw new IllegalStateException(name + ": unknown executable tag " + tag);
  }

  private static String decodeAuthorityField(final byte[] payload, final String field) {
    return decodeAccountIdPayload(payload, field);
  }

  private static String decodeAccountIdPayload(final byte[] payload, final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final long controllerTag = UINT32_ADAPTER.decode(decoder);
    if (controllerTag == 0L) {
      final byte[] publicKeyField = readField(decoder, field + ".controller.public_key");
      final byte[] publicKeyPayload =
          decodeFieldPayload(publicKeyField, BYTE_VECTOR_ADAPTER, field + ".controller.public_key");
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException(field + ": trailing bytes after AccountController payload");
      }
      final PublicKeyPayload payloadData = decodeCompactPublicKeyPayload(publicKeyPayload);
      if (payloadData == null) {
        throw new IllegalArgumentException(field + ": invalid single-key AccountController payload");
      }
      return renderSingleAuthority(payloadData, field);
    }
    if (controllerTag == 1L) {
      final byte[] policyField = readField(decoder, field + ".controller.multisig_policy");
      final AccountAddress.MultisigPolicyPayload policy =
          decodeFieldPayload(
              policyField,
              MULTISIG_POLICY_ADAPTER,
              field + ".controller.multisig_policy");
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException(field + ": trailing bytes after AccountController payload");
      }
      return renderMultisigAuthority(policy, field);
    }
    throw new IllegalArgumentException(field + ": unsupported AccountController tag " + controllerTag);
  }

  private static PublicKeyPayload decodePublicKeyLiteral(final String literal) {
    if (literal == null || literal.isBlank()) {
      return null;
    }
    String trimmed = literal.trim();
    final int colonIndex = trimmed.indexOf(':');
    if (colonIndex > 0) {
      trimmed = trimmed.substring(colonIndex + 1);
    }
    if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
      return null;
    }
    if ((trimmed.length() & 1) == 1) {
      return null;
    }
    if (!trimmed.matches("(?i)[0-9a-f]+")) {
      return null;
    }
    final byte[] bytes = hexToBytes(trimmed);
    final Varint.DecodeResult code = Varint.decode(bytes, 0);
    final Varint.DecodeResult len = Varint.decode(bytes, code.nextOffset());
    if (len.value() > Integer.MAX_VALUE) {
      return null;
    }
    final int payloadOffset = len.nextOffset();
    final int payloadLength = (int) len.value();
    if (payloadOffset + payloadLength != bytes.length) {
      return null;
    }
    final int curveId = curveIdForMultihashCode(code.value());
    if (curveId < 0) {
      return null;
    }
    final byte[] keyBytes =
        Arrays.copyOfRange(bytes, payloadOffset, payloadOffset + payloadLength);
    return new PublicKeyPayload(curveId, keyBytes);
  }

  private static PublicKeyPayload decodeCompactPublicKeyPayload(final byte[] payload) {
    if (payload == null || payload.length == 0) {
      return null;
    }
    final int curveId = curveIdForCompactAlgorithmTag(payload[0] & 0xFF);
    if (curveId < 0) {
      return null;
    }
    return new PublicKeyPayload(curveId, Arrays.copyOfRange(payload, 1, payload.length));
  }

  private static int curveIdForCompactAlgorithmTag(final int tag) {
    return switch (tag) {
      case 0 -> 0x01;
      case 1 -> 0x04;
      case 2 -> 0x03;
      case 3 -> 0x05;
      case 4 -> 0x02;
      case 5 -> 0x0A;
      case 6 -> 0x0B;
      case 7 -> 0x0C;
      case 8 -> 0x0D;
      case 9 -> 0x0E;
      case 10 -> 0x0F;
      default -> -1;
    };
  }

  private static int curveIdForMultihashCode(final long code) {
    if (code == 0xedL) {
      return 0x01;
    }
    if (code == 0xeeL) {
      return 0x02;
    }
    if (code == 0x1200L) {
      return 0x0A;
    }
    if (code == 0x1201L) {
      return 0x0B;
    }
    if (code == 0x1202L) {
      return 0x0C;
    }
    if (code == 0x1203L) {
      return 0x0D;
    }
    if (code == 0x1204L) {
      return 0x0E;
    }
    if (code == 0x1306L) {
      return 0x0F;
    }
    return -1;
  }

  private static String renderSingleAuthority(final PublicKeyPayload payload, final String field) {
    final String algorithm = algorithmForCurveId(payload.curveId);
    if (algorithm == null) {
      throw new IllegalArgumentException(
          field + ": unsupported curve id in AccountController payload");
    }
    try {
      final AccountAddress address = AccountAddress.fromAccount(payload.keyBytes, algorithm);
      return address.toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalArgumentException(field + ": invalid single-key AccountController payload", ex);
    }
  }

  private static String renderMultisigAuthority(
      final AccountAddress.MultisigPolicyPayload policy,
      final String field) {
    try {
      return AccountAddress.fromMultisigPolicy(policy)
          .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalArgumentException(field + ": invalid multisig AccountController payload", ex);
    }
  }

  private static String algorithmForCurveId(final int curveId) {
    switch (curveId) {
      case 0x01:
        return "ed25519";
      case 0x02:
        return "ml-dsa";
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
        return null;
    }
  }

  private static byte[] hexToBytes(final String hex) {
    final int len = hex.length();
    final byte[] out = new byte[len / 2];
    for (int i = 0; i < len; i += 2) {
      final int high = Character.digit(hex.charAt(i), 16);
      final int low = Character.digit(hex.charAt(i + 1), 16);
      if (high < 0 || low < 0) {
        throw new IllegalArgumentException("Invalid hex literal");
      }
      out[i / 2] = (byte) ((high << 4) + low);
    }
    return out;
  }

  private static List<InstructionEnvelope> decodeInstructionEnvelopes(
      final byte[] payload,
      final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final List<InstructionEnvelope> instructions = INSTRUCTION_LIST_ADAPTER.decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(field + ": instruction list has trailing bytes");
    }
    for (final InstructionEnvelope envelope : instructions) {
      if (envelope.wireName().isBlank()) {
        throw new IllegalStateException(field + ": instruction name must not be blank");
      }
      final NoritoHeader.DecodeResult decoded = NoritoHeader.decode(envelope.payload(), null);
      decoded.header().validateChecksum(decoded.payload());
    }
    final NoritoEncoder encoder = new NoritoEncoder(decoder.flags());
    INSTRUCTION_LIST_ADAPTER.encode(encoder, instructions);
    final byte[] reencoded = encoder.toByteArray();
    if (!Arrays.equals(reencoded, payload)) {
      throw new IllegalStateException(field + ": instruction list encoding drift detected");
    }
    return instructions;
  }

  private static void validateMetadataField(final byte[] payload, final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final List<MetadataEntry> entries = METADATA_ENTRY_LIST_ADAPTER.decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(field + ": metadata has trailing bytes");
    }
    final Map<String, String> seen = new LinkedHashMap<>();
    String previousKey = null;
    for (final MetadataEntry entry : entries) {
      final String key = entry.key();
      if (key.isBlank()) {
        throw new IllegalStateException(field + ": metadata key must not be blank");
      }
      if (seen.put(key, entry.value()) != null) {
        throw new IllegalStateException(field + ": duplicate metadata key " + key);
      }
      if (previousKey != null && previousKey.compareTo(key) > 0) {
        throw new IllegalStateException(field + ": metadata keys must be sorted");
      }
      previousKey = key;
    }
    final NoritoEncoder encoder = new NoritoEncoder(decoder.flags());
    METADATA_ENTRY_LIST_ADAPTER.encode(encoder, entries);
    final byte[] reencoded = encoder.toByteArray();
    if (!Arrays.equals(reencoded, payload)) {
      throw new IllegalStateException(field + ": metadata encoding drift detected");
    }
  }

  private static <T> T decodeFieldPayload(
      final byte[] payload,
      final TypeAdapter<T> adapter,
      final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final T value = adapter.decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalStateException(field + ": trailing bytes after field payload");
    }
    return value;
  }

  private static final class MultisigPolicyPayloadAdapter
      implements TypeAdapter<AccountAddress.MultisigPolicyPayload> {
    @Override
    public void encode(
        final NoritoEncoder encoder, final AccountAddress.MultisigPolicyPayload value) {
      throw new UnsupportedOperationException("Encoding multisig policy payloads is not used");
    }

    @Override
    public AccountAddress.MultisigPolicyPayload decode(final NoritoDecoder decoder) {
      final int version = Math.toIntExact(UINT8_ADAPTER.decode(decoder));
      final int threshold = Math.toIntExact(UINT16_ADAPTER.decode(decoder));
      final List<AccountAddress.MultisigMemberPayload> members =
          MULTISIG_MEMBER_LIST_ADAPTER.decode(decoder);
      return AccountAddress.MultisigPolicyPayload.of(version, threshold, members);
    }
  }

  private static final class MultisigMemberPayloadAdapter
      implements TypeAdapter<AccountAddress.MultisigMemberPayload> {
    @Override
    public void encode(
        final NoritoEncoder encoder, final AccountAddress.MultisigMemberPayload value) {
      throw new UnsupportedOperationException("Encoding multisig member payloads is not used");
    }

    @Override
    public AccountAddress.MultisigMemberPayload decode(final NoritoDecoder decoder) {
      final byte[] publicKeyPayload = BYTE_VECTOR_ADAPTER.decode(decoder);
      final int weight = Math.toIntExact(UINT16_ADAPTER.decode(decoder));
      final PublicKeyPayload payload = decodeCompactPublicKeyPayload(publicKeyPayload);
      if (payload == null) {
        throw new IllegalArgumentException("Invalid multisig member public key");
      }
      return AccountAddress.MultisigMemberPayload.of(payload.curveId, weight, payload.keyBytes);
    }
  }

  private static final class SignedParts {
    private final byte[] signature;
    private final byte[] payloadBytes;
    private final AuthorityWitness authorityWitness;

    private SignedParts(
        final byte[] signature,
        final byte[] payloadBytes,
        final AuthorityWitness authorityWitness) {
      this.signature = signature;
      this.payloadBytes = payloadBytes;
      this.authorityWitness = authorityWitness;
    }

    private AuthorityWitness authorityWitness() {
      return authorityWitness;
    }

    private byte[] signature() {
      return Arrays.copyOf(signature, signature.length);
    }

    private byte[] payloadBytes() {
      return Arrays.copyOf(payloadBytes, payloadBytes.length);
    }
  }

  private static final class RawPayload {
    private final String networkId;
    private final String authority;
    private final long creationTimeMs;
    private final Optional<Long> timeToLiveMs;
    private final Optional<Long> nonce;
    private final ExecutableEnvelope executable;

    private RawPayload(
        final String networkId,
        final String authority,
        final long creationTimeMs,
        final Optional<Long> timeToLiveMs,
        final Optional<Long> nonce,
        final ExecutableEnvelope executable) {
      this.networkId = networkId;
      this.authority = authority;
      this.creationTimeMs = creationTimeMs;
      this.timeToLiveMs = timeToLiveMs;
      this.nonce = nonce;
      this.executable = executable;
    }

    private String networkId() {
      return networkId;
    }

    private String authority() {
      return authority;
    }

    private long creationTimeMs() {
      return creationTimeMs;
    }

    private Optional<Long> timeToLiveMs() {
      return timeToLiveMs;
    }

    private Optional<Long> nonce() {
      return nonce;
    }

    private ExecutableEnvelope executable() {
      return executable;
    }
  }

  private static final class ExecutableEnvelope {
    private enum Kind {
      IVM,
      INSTRUCTIONS,
      CONTRACT_CALL,
      BATCH
    }

    private final Kind kind;
    private final byte[] ivmBytes;
    private final List<InstructionEnvelope> instructions;
    private final ContractInvocationEnvelope contractInvocation;
    private final List<ExecutableBatchItemEnvelope> batchItems;

    private ExecutableEnvelope(
        final Kind kind,
        final byte[] ivmBytes,
        final List<InstructionEnvelope> instructions,
        final ContractInvocationEnvelope contractInvocation,
        final List<ExecutableBatchItemEnvelope> batchItems) {
      this.kind = kind;
      this.ivmBytes = ivmBytes;
      this.instructions = instructions;
      this.contractInvocation = contractInvocation;
      this.batchItems = batchItems;
    }

    private static ExecutableEnvelope forIvm(final byte[] ivmBytes) {
      return new ExecutableEnvelope(
          Kind.IVM, Arrays.copyOf(ivmBytes, ivmBytes.length), null, null, null);
    }

    private static ExecutableEnvelope forInstructions(final List<InstructionEnvelope> instructions) {
      return new ExecutableEnvelope(
          Kind.INSTRUCTIONS, new byte[0], new ArrayList<>(instructions), null, null);
    }

    private static ExecutableEnvelope forContractCall(
        final ContractInvocationEnvelope invocation) {
      return new ExecutableEnvelope(Kind.CONTRACT_CALL, new byte[0], null, invocation, null);
    }

    private static ExecutableEnvelope forBatch(
        final List<ExecutableBatchItemEnvelope> items) {
      return new ExecutableEnvelope(
          Kind.BATCH, new byte[0], null, null, new ArrayList<>(items));
    }

    private boolean isIvm() {
      return kind == Kind.IVM;
    }

    private boolean isInstructions() {
      return kind == Kind.INSTRUCTIONS;
    }

    private boolean isContractCall() {
      return kind == Kind.CONTRACT_CALL;
    }

    private boolean isBatch() {
      return kind == Kind.BATCH;
    }

    private byte[] ivmBytes() {
      return Arrays.copyOf(ivmBytes, ivmBytes.length);
    }

    private List<InstructionEnvelope> instructions() {
      if (instructions == null) {
        return Collections.emptyList();
      }
      return new ArrayList<>(instructions);
    }

    private ContractInvocationEnvelope contractInvocation() {
      if (!isContractCall()) {
        throw new IllegalStateException("Executable envelope does not contain a contract call");
      }
      return contractInvocation;
    }

    private List<ExecutableBatchItemEnvelope> batchItems() {
      if (batchItems == null) {
        return Collections.emptyList();
      }
      return new ArrayList<>(batchItems);
    }
  }

  private static final class InstructionEnvelope {
    private final String wireName;
    private final byte[] payload;

    private InstructionEnvelope(final String wireName, final byte[] payload) {
      this.wireName = wireName;
      this.payload = payload;
    }

    private String wireName() {
      return wireName;
    }

    private byte[] payload() {
      return Arrays.copyOf(payload, payload.length);
    }
  }

  private static final class InstructionEnvelopeAdapter implements TypeAdapter<InstructionEnvelope> {
    @Override
    public void encode(final NoritoEncoder encoder, final InstructionEnvelope value) {
      encodeSizedField(encoder, STRING_ADAPTER, value.wireName());
      encodeSizedField(encoder, RAW_BYTE_VECTOR_ADAPTER, value.payload());
    }

    @Override
    public InstructionEnvelope decode(final NoritoDecoder decoder) {
      final String name = decodeSizedField(decoder, STRING_ADAPTER, "instruction.name");
      final byte[] payload =
          decodeSizedField(decoder, RAW_BYTE_VECTOR_ADAPTER, "instruction.payload");
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("Instruction envelope has trailing bytes");
      }
      return new InstructionEnvelope(name, payload);
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class ContractInvocationEnvelope {
    private final String contractAddress;
    private final byte[] expectedCodeHash;
    private final String entrypoint;
    private final byte[] arguments;

    private ContractInvocationEnvelope(
        final String contractAddress,
        final byte[] expectedCodeHash,
        final String entrypoint,
        final byte[] arguments) {
      this.contractAddress = contractAddress;
      this.expectedCodeHash = Arrays.copyOf(expectedCodeHash, expectedCodeHash.length);
      this.entrypoint = entrypoint;
      this.arguments = arguments == null ? null : Arrays.copyOf(arguments, arguments.length);
    }

    private String contractAddress() {
      return contractAddress;
    }

    private byte[] expectedCodeHash() {
      return Arrays.copyOf(expectedCodeHash, expectedCodeHash.length);
    }

    private String entrypoint() {
      return entrypoint;
    }

    private byte[] arguments() {
      return arguments == null ? null : Arrays.copyOf(arguments, arguments.length);
    }
  }

  private static final class ContractArgumentRecordEnvelopeAdapter
      implements TypeAdapter<byte[]> {
    @Override
    public void encode(final NoritoEncoder encoder, final byte[] value) {
      if (value.length > ContractInvocation.MAX_ARGUMENT_BYTES) {
        throw new IllegalArgumentException("ContractInvocation arguments exceed the wire limit");
      }
      encoder.writeLength(value.length, false);
      encoder.writeBytes(value);
    }

    @Override
    public byte[] decode(final NoritoDecoder decoder) {
      final long length = decoder.readLength(false);
      if (length > ContractInvocation.MAX_ARGUMENT_BYTES) {
        throw new IllegalArgumentException("ContractInvocation arguments exceed the wire limit");
      }
      return decoder.readBytes(Math.toIntExact(length));
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class ContractInvocationEnvelopeAdapter
      implements TypeAdapter<ContractInvocationEnvelope> {
    @Override
    public void encode(
        final NoritoEncoder encoder, final ContractInvocationEnvelope value) {
      encodeSizedField(encoder, STRING_ADAPTER, value.contractAddress());
      encodeSizedField(encoder, FIXED_HASH_ADAPTER, value.expectedCodeHash());
      encodeSizedField(encoder, STRING_ADAPTER, value.entrypoint());
      encodeSizedField(
          encoder,
          OPTIONAL_CONTRACT_ARGUMENT_RECORD_ADAPTER,
          Optional.ofNullable(value.arguments()));
    }

    @Override
    public ContractInvocationEnvelope decode(final NoritoDecoder decoder) {
      final String contractAddress =
          decodeSizedField(decoder, STRING_ADAPTER, "contract_invocation.contract_address");
      final byte[] expectedCodeHash =
          decodeSizedField(
              decoder, FIXED_HASH_ADAPTER, "contract_invocation.expected_code_hash");
      final String entrypoint =
          decodeSizedField(decoder, STRING_ADAPTER, "contract_invocation.entrypoint");
      final Optional<byte[]> arguments =
          decodeSizedField(
              decoder,
              OPTIONAL_CONTRACT_ARGUMENT_RECORD_ADAPTER,
              "contract_invocation.arguments");
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("ContractInvocation has trailing bytes");
      }
      return new ContractInvocationEnvelope(
          contractAddress, expectedCodeHash, entrypoint, arguments.orElse(null));
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class ExecutableBatchItemEnvelope {
    private enum Kind {
      INSTRUCTION,
      CONTRACT_CALL
    }

    private final Kind kind;
    private final InstructionEnvelope instruction;
    private final ContractInvocationEnvelope contractInvocation;

    private ExecutableBatchItemEnvelope(
        final Kind kind,
        final InstructionEnvelope instruction,
        final ContractInvocationEnvelope contractInvocation) {
      this.kind = kind;
      this.instruction = instruction;
      this.contractInvocation = contractInvocation;
    }

    private static ExecutableBatchItemEnvelope forInstruction(
        final InstructionEnvelope instruction) {
      return new ExecutableBatchItemEnvelope(Kind.INSTRUCTION, instruction, null);
    }

    private static ExecutableBatchItemEnvelope forContractCall(
        final ContractInvocationEnvelope invocation) {
      return new ExecutableBatchItemEnvelope(Kind.CONTRACT_CALL, null, invocation);
    }

    private boolean isInstruction() {
      return kind == Kind.INSTRUCTION;
    }

    private boolean isContractCall() {
      return kind == Kind.CONTRACT_CALL;
    }

    private InstructionEnvelope instruction() {
      if (!isInstruction()) {
        throw new IllegalStateException("Batch item does not contain an instruction");
      }
      return instruction;
    }

    private ContractInvocationEnvelope contractInvocation() {
      if (!isContractCall()) {
        throw new IllegalStateException("Batch item does not contain a contract call");
      }
      return contractInvocation;
    }
  }

  private static final class ExecutableBatchItemEnvelopeAdapter
      implements TypeAdapter<ExecutableBatchItemEnvelope> {
    @Override
    public void encode(final NoritoEncoder encoder, final ExecutableBatchItemEnvelope value) {
      if (value.isInstruction()) {
        UINT32_ADAPTER.encode(encoder, 0L);
        encodeSizedField(encoder, INSTRUCTION_ENVELOPE_ADAPTER, value.instruction());
        return;
      }
      if (value.isContractCall()) {
        UINT32_ADAPTER.encode(encoder, 1L);
        encodeSizedField(encoder, CONTRACT_INVOCATION_ADAPTER, value.contractInvocation());
        return;
      }
      throw new IllegalArgumentException("Unknown executable batch item envelope");
    }

    @Override
    public ExecutableBatchItemEnvelope decode(final NoritoDecoder decoder) {
      final long tag = UINT32_ADAPTER.decode(decoder);
      final ExecutableBatchItemEnvelope item;
      if (tag == 0L) {
        item =
            ExecutableBatchItemEnvelope.forInstruction(
                decodeSizedField(
                    decoder, INSTRUCTION_ENVELOPE_ADAPTER, "batch_item.instruction"));
      } else if (tag == 1L) {
        item =
            ExecutableBatchItemEnvelope.forContractCall(
                decodeSizedField(
                    decoder, CONTRACT_INVOCATION_ADAPTER, "batch_item.contract_call"));
      } else {
        throw new IllegalArgumentException("Unknown executable batch item tag " + tag);
      }
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("Executable batch item has trailing bytes");
      }
      return item;
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static void assertInstructionPayloadsMatch(
      final String name,
      final List<InstructionEnvelope> rawInstructions,
      final List<InstructionBox> decodedInstructions) {
    assertEquals(
        name + ": instruction count mismatch",
        rawInstructions.size(),
        decodedInstructions.size());
    for (int i = 0; i < rawInstructions.size(); i++) {
      final InstructionEnvelope raw = rawInstructions.get(i);
      final InstructionBox decoded = decodedInstructions.get(i);
      if (!(decoded.payload() instanceof InstructionBox.WirePayload wirePayload)) {
        throw new IllegalStateException(
            name + ": instruction payload at index " + i + " must remain wire-framed");
      }
      assertEquals(
          name + ": instruction wire name mismatch at index " + i,
          raw.wireName(),
          wirePayload.wireName());
      assertArrayEquals(
          name + ": instruction wire payload mismatch at index " + i,
          raw.payload(),
          wirePayload.payloadBytes());
    }
  }

  private static void assertContractInvocationMatches(
      final String name,
      final ContractInvocationEnvelope raw,
      final ContractInvocation decoded) {
    assertEquals(
        name + ": contract address mismatch",
        raw.contractAddress(),
        decoded.contractAddress());
    assertArrayEquals(
        name + ": expected code hash mismatch",
        raw.expectedCodeHash(),
        decoded.expectedCodeHash());
    assertEquals(
        name + ": contract entrypoint mismatch",
        raw.entrypoint(),
        decoded.entrypoint());
    assertArrayEquals(
        name + ": contract arguments mismatch",
        raw.arguments(),
        decoded.arguments());
  }

  private static void assertBatchPayloadsMatch(
      final String name,
      final List<ExecutableBatchItemEnvelope> rawItems,
      final List<ExecutableBatchItem> decodedItems) {
    assertEquals(name + ": batch item count mismatch", rawItems.size(), decodedItems.size());
    for (int index = 0; index < rawItems.size(); index++) {
      final ExecutableBatchItemEnvelope raw = rawItems.get(index);
      final ExecutableBatchItem decoded = decodedItems.get(index);
      final String itemName = name + ": batch item " + index;
      if (raw.isInstruction()) {
        assertTrue(itemName + " tag mismatch", decoded.isInstruction());
        assertInstructionPayloadsMatch(
            itemName,
            Collections.singletonList(raw.instruction()),
            Collections.singletonList(decoded.instruction()));
      } else if (raw.isContractCall()) {
        assertTrue(itemName + " tag mismatch", decoded.isContractCall());
        assertContractInvocationMatches(
            itemName, raw.contractInvocation(), decoded.contractInvocation());
      } else {
        throw new IllegalStateException(itemName + " has an unknown independently decoded tag");
      }
    }
  }

  private static final class MetadataEntry {
    private final String key;
    private final String value;

    private MetadataEntry(final String key, final String value) {
      this.key = key;
      this.value = value;
    }

    private String key() {
      return key;
    }

    private String value() {
      return value;
    }
  }

  private static final class MetadataEntryAdapter implements TypeAdapter<MetadataEntry> {
    @Override
    public void encode(final NoritoEncoder encoder, final MetadataEntry value) {
      encodeSizedField(encoder, STRING_ADAPTER, value.key());
      encodeSizedField(encoder, JSON_ADAPTER, value.value());
    }

    @Override
    public MetadataEntry decode(final NoritoDecoder decoder) {
      final String key = decodeSizedField(decoder, STRING_ADAPTER, "metadata.key");
      final String value = decodeSizedField(decoder, JSON_ADAPTER, "metadata.value");
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("Metadata entry has trailing bytes");
      }
      return new MetadataEntry(key, value);
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class JsonAdapter implements TypeAdapter<String> {
    @Override
    public void encode(final NoritoEncoder encoder, final String value) {
      if (value == null) {
        throw new IllegalArgumentException("Metadata values must not be null");
      }
      encodeSizedField(encoder, STRING_ADAPTER, value);
    }

    @Override
    public String decode(final NoritoDecoder decoder) {
      return decodeSizedField(decoder, STRING_ADAPTER, "metadata.value.json");
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class SigningKey {
    private final byte[] publicKey;

    private SigningKey(final byte[] publicKey) {
      this.publicKey = Arrays.copyOf(publicKey, publicKey.length);
    }

    private byte[] publicKey() {
      return Arrays.copyOf(publicKey, publicKey.length);
    }
  }

  private static Map<String, TransactionPayloadFixtures.Fixture> loadPayloadFixtures(final Path baseDir)
      throws Exception {
    Path payloadPath = resolveFixturePath("transaction_payloads.json");
    if (baseDir != null) {
      final Path local = baseDir.resolve("transaction_payloads.json");
      if (Files.exists(local)) {
        payloadPath = local;
      }
    }
    final List<TransactionPayloadFixtures.Fixture> fixtures = TransactionPayloadFixtures.load(payloadPath);
    final Map<String, TransactionPayloadFixtures.Fixture> map = new LinkedHashMap<>();
    for (TransactionPayloadFixtures.Fixture fixture : fixtures) {
      if (map.put(fixture.name(), fixture) != null) {
        throw new IllegalStateException("Duplicate fixture name: " + fixture.name());
      }
    }
    return map;
  }

  private static Path resolveFixturePath(final String filename) {
    final String[] candidates =
        new String[] {
          "java/iroha_android/src/test/resources/" + filename,
          "src/test/resources/" + filename,
          "../src/test/resources/" + filename,
          "../../src/test/resources/" + filename
        };
    for (final String candidate : candidates) {
      final Path path = Paths.get(candidate);
      if (Files.exists(path)) {
        return path;
      }
    }
    throw new IllegalStateException(
        "Fixture not found: " + Paths.get(candidates[0]).toAbsolutePath());
  }

  private static boolean optionalLongEquals(final Optional<Long> optional, final Long expected) {
    if (!optional.isPresent() && expected == null) {
      return true;
    }
    return optional.isPresent() && expected != null && Objects.equals(optional.get(), expected);
  }

  private static String normalizeAuthority(final String authority) {
    if (authority == null) {
      return null;
    }
    return authority.trim();
  }

  private static Map<String, Object> asMap(final Object value, final String field) {
    if (!(value instanceof Map)) {
      throw new IllegalStateException("Expected object for " + field);
    }
    @SuppressWarnings("unchecked")
    final Map<?, ?> raw = (Map<?, ?>) value;
    final Map<String, Object> copy = new LinkedHashMap<>();
    raw.forEach((key, v) -> copy.put(Objects.toString(key), v));
    return copy;
  }

  private static List<Object> asList(final Object value, final String field) {
    if (!(value instanceof List)) {
      throw new IllegalStateException("Expected array for " + field);
    }
    @SuppressWarnings("unchecked")
    final List<Object> list = (List<Object>) value;
    return new ArrayList<>(list);
  }

  private static String requireString(final Object value, final String field) {
    if (!(value instanceof String) || ((String) value).trim().isEmpty()) {
      throw new IllegalStateException(field + " must be a non-empty string");
    }
    return (String) value;
  }

  private static String requireNetworkId(final Object value, final String field) {
    final String networkId = requireString(value, field);
    final String canonical;
    try {
      canonical = HashLiteral.canonicalize(HashLiteral.decode(networkId));
    } catch (final IllegalArgumentException ex) {
      throw new IllegalStateException(field + " must be a canonical network hash identity", ex);
    }
    if (!canonical.equals(networkId)) {
      throw new IllegalStateException(field + " must use its exact canonical hash encoding");
    }
    try {
      NetworkId.parse(networkId);
    } catch (final IllegalArgumentException ex) {
      throw new IllegalStateException(field + " must be a canonical network hash identity", ex);
    }
    return networkId;
  }

  private static long requireNumber(final Object value, final String field) {
    if (!(value instanceof Number)) {
      throw new IllegalStateException(field + " must be a number");
    }
    return ((Number) value).longValue();
  }

  private static Long optionalNumber(final Object value) {
    if (value == null) {
      return null;
    }
    if (!(value instanceof Number)) {
      throw new IllegalStateException("Expected number or null");
    }
    return ((Number) value).longValue();
  }

  private static long requirePositiveInteger(
      final Map<?, ?> map, final String key, final String field) {
    if (!map.containsKey(key)) {
      throw new IllegalStateException(field + " is required");
    }
    final Object value = map.get(key);
    if (!(value instanceof Byte
        || value instanceof Short
        || value instanceof Integer
        || value instanceof Long)) {
      throw new IllegalStateException(field + " must be an integer");
    }
    final long decoded = ((Number) value).longValue();
    if (decoded <= 0) {
      throw new IllegalStateException(field + " must be positive");
    }
    return decoded;
  }

  private static void assertRejectsTtl(
      final Map<String, Object> fixture, final String context) {
    try {
      requirePositiveInteger(fixture, "time_to_live_ms", "fixture.time_to_live_ms");
      fail(context + " must be rejected");
    } catch (final IllegalStateException expected) {
      assertTrue(expected.getMessage().contains("time_to_live_ms"));
    }
  }

}
