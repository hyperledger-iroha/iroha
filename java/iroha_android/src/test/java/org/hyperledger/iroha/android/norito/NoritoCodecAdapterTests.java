package org.hyperledger.iroha.android.norito;

import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.Base64;
import java.util.Collections;
import java.nio.charset.StandardCharsets;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import org.hyperledger.iroha.android.client.JsonEncoder;
import org.hyperledger.iroha.android.client.JsonParser;
import org.hyperledger.iroha.android.address.AccountAddress;
import org.hyperledger.iroha.android.testing.TestEd25519Keys;
import org.hyperledger.iroha.android.IrohaKeyManager;
import org.hyperledger.iroha.android.KeyManagementException;
import org.hyperledger.iroha.android.model.ContractInvocation;
import org.hyperledger.iroha.android.model.Executable;
import org.hyperledger.iroha.android.model.ExecutableBatchItem;
import org.hyperledger.iroha.android.model.FeeChargeKind;
import org.hyperledger.iroha.android.model.FeeChargeLimit;
import org.hyperledger.iroha.android.model.FeePaymentIntent;
import org.hyperledger.iroha.android.model.InstructionBox;
import org.hyperledger.iroha.android.model.instructions.TransferWirePayloadEncoder;
import org.hyperledger.iroha.android.model.JsonValue;
import org.hyperledger.iroha.android.model.NetworkId;
import org.hyperledger.iroha.android.testing.TestAssetDefinitionIds;
import org.hyperledger.iroha.android.model.TransactionPayload;
import org.hyperledger.iroha.android.crypto.Blake2b;
import org.hyperledger.iroha.android.crypto.MlDsaPublicKeyAdmission;
import org.hyperledger.iroha.android.crypto.SignatureAdmission;
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge;
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm;
import org.hyperledger.iroha.sdk.tx.MultisigSignature;
import org.hyperledger.iroha.sdk.tx.MultisigSignatures;
import org.hyperledger.iroha.sdk.address.PublicKeyCodecKt;
import org.hyperledger.iroha.sdk.tx.AuthorityWitness;
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember;
import org.hyperledger.iroha.sdk.tx.SignedTransaction;
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher;
import org.hyperledger.iroha.sdk.tx.norito.AuthorityWitnessCodec;
import org.hyperledger.iroha.sdk.tx.norito.SignedTransactionEncoder;
import org.hyperledger.iroha.android.tx.TransactionBuilder;
import org.hyperledger.iroha.android.util.HashLiteral;
import org.hyperledger.iroha.android.SigningException;
import org.hyperledger.iroha.android.client.TairaTestnetProfile;
import org.hyperledger.iroha.norito.NoritoAdapters;
import org.hyperledger.iroha.norito.NoritoCodec;
import org.hyperledger.iroha.norito.NoritoEncoder;
import org.hyperledger.iroha.norito.NoritoDecoder;
import org.hyperledger.iroha.norito.NoritoHeader;
import org.hyperledger.iroha.norito.TypeAdapter;
import org.junit.Test;

public final class NoritoCodecAdapterTests {

  private static final String DS_ASSET_DEFINITION_ID = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv";
  private static final NetworkId TEST_NETWORK_ID =
      NetworkId.parse(
          "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");
  private static final TypeAdapter<byte[]> BYTE_VECTOR_ADAPTER = NoritoAdapters.byteVecAdapter();
  private static final TypeAdapter<byte[]> RAW_BYTE_VECTOR_ADAPTER = NoritoAdapters.rawByteVecAdapter();
  private static final TypeAdapter<List<RawMetadataEntry>> RAW_METADATA_ADAPTER =
      NoritoAdapters.sequence(new RawMetadataEntryAdapter());

  @Test
  public void runCodecScenarios() throws Exception {
    runAll();
  }

  public static void main(final String[] args) throws Exception {
    runAll();
  }

  private static void runAll() throws Exception {
    javaCodecRoundTripsPayload();
    javaSignedTairaTransferRoundTripsAuthorityAndDestination();
    javaCodecEncodesAccountIdAuthority();
    javaCodecEncodesMultisigAuthority();
    javaCodecVerifiesExactMultisigProposeExecutable();
    javaCodecMatchesSharedCustomInstructionFrame();
    javaCodecEncodesMultisigSignatures();
    javaCodecRoundTripsMultisigSignaturesOfEveryCompactCurve();
    javaCodecRejectsMalformedSignedTransactions();
    javaCodecEncodesNetworkIdLayout();
    rejectsLegacyChainIdArchive();
    javaCodecSupportsInstructionsVariant();
    javaCodecSupportsWireInstructionPayloads();
    javaCodecSupportsContractCallVariant();
    javaCodecSupportsMixedBatchVariant();
    javaCodecRejectsOversizedContractArgumentRecord();
    javaCodecEncodesIvmBytecodeLayout();
    javaCodecEncodesInstructionLayout();
    javaCodecEncodesTypedFeePayment();
    System.out.println("[IrohaAndroid] Norito codec scaffolding tests passed.");
  }

  private static void javaCodecRoundTripsPayload() throws NoritoException {
    final byte[] instructions = "android-instructions".getBytes();
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x01))
            .setCreationTimeMs(1_735_000_000_123L)
            .setExecutable(Executable.ivm(instructions))
            .setTimeToLiveMs(5_000L)
            .setNonce(42)
            .putMetadata("purpose", "unit-test")
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);

    final TransactionPayload decoded = adapter.decodeTransaction(encoded);
    assert decoded.networkId().equals(TEST_NETWORK_ID) : "NetworkId must round-trip";
    assert decoded.authority().equals(payload.authority()) : "Authority must round-trip";
    assert decoded.creationTimeMs() == 1_735_000_000_123L : "creation_time_ms must round-trip";
    assert Arrays.equals(instructions, decoded.executable().ivmBytes())
        : "Decoded payload should match original instructions";
    assert decoded.timeToLiveMs().orElseThrow() == 5_000L : "TTL must round-trip";
    assert decoded.nonce().orElseThrow() == 42L : "Nonce must round-trip";
    assert JsonValue.string("unit-test").equals(decoded.metadata().get("purpose"))
        : "Metadata must round-trip";
    assertBarePayload(encoded);
  }

  private static void javaCodecVerifiesExactMultisigProposeExecutable()
      throws NoritoException {
    final String account = sampleAuthority((byte) 0x35);
    final InstructionBox transfer =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            DS_ASSET_DEFINITION_ID + "#" + account, "2", sampleAuthority((byte) 0x36));
    final byte[] encodedTransfer = NoritoJavaCodecAdapter.encodeInstructionBox(transfer);
    final List<byte[]> expected = List.of(encodedTransfer);
    final byte[] instructionsHash =
        NoritoJavaCodecAdapter.hashCanonicalInstructionBoxes(expected);

    final Map<String, Object> proposeBody = new LinkedHashMap<>();
    proposeBody.put("account", account);
    proposeBody.put(
        "instructions", List.of(Base64.getEncoder().encodeToString(encodedTransfer)));
    proposeBody.put("transaction_ttl_ms", null);
    final InstructionBox propose = multisigCustomInstruction("Propose", proposeBody);

    final Map<String, Object> approveBody = new LinkedHashMap<>();
    approveBody.put("account", account);
    approveBody.put("instructions_hash", HashLiteral.canonicalize(instructionsHash));
    final InstructionBox approve = multisigCustomInstruction("Approve", approveBody);
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList()))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(account)
            .setCreationTimeMs(1_735_000_111_000L)
            .setExecutable(Executable.instructions(List.of(propose, approve)))
            .build();

    final byte[] verified =
        NoritoJavaCodecAdapter.verifyCanonicalMultisigProposeExecutable(
            payload, account, expected);
    assert Arrays.equals(instructionsHash, verified)
        : "multisig executable verifier must return the exact local instruction hash";

    final Map<String, Object> wrongAccountBody = new LinkedHashMap<>(proposeBody);
    wrongAccountBody.put("account", sampleAuthority((byte) 0x37));
    final TransactionPayload substitutedAccount =
        payload.toBuilder()
            .setExecutable(
                Executable.instructions(
                    List.of(multisigCustomInstruction("Propose", wrongAccountBody), approve)))
            .build();
    expectNoritoFailure(
        () ->
            NoritoJavaCodecAdapter.verifyCanonicalMultisigProposeExecutable(
                substitutedAccount, account, expected));

    final Map<String, Object> wrongApproveBody = new LinkedHashMap<>(approveBody);
    wrongApproveBody.put("instructions_hash", HashLiteral.canonicalize(new byte[32]));
    final TransactionPayload substitutedApproval =
        payload.toBuilder()
            .setExecutable(
                Executable.instructions(
                    List.of(propose, multisigCustomInstruction("Approve", wrongApproveBody))))
            .build();
    expectNoritoFailure(
        () ->
            NoritoJavaCodecAdapter.verifyCanonicalMultisigProposeExecutable(
                substitutedApproval, account, expected));

    final byte[] differentTransfer = encodedTransfer.clone();
    differentTransfer[differentTransfer.length - 1] ^= 1;
    expectNoritoFailure(
        () ->
            NoritoJavaCodecAdapter.verifyCanonicalMultisigProposeExecutable(
                payload, account, List.of(differentTransfer)));

    // Golden from the Rust codec through @iroha/iroha-js. It guards the cross-SDK
    // CustomInstruction schema and nested Json field layout, not just a Java encode/decode round
    // trip.
    final String goldenAccount =
        "testQﾌﾓﾛAWZﾌEwﾕｹBFﾍLﾃsRiRaﾘzbkﾘﾗﾗyヱｸﾕwﾋ8KWDｵｲﾇYDRF8ﾉｷヰﾀｸﾅVnzﾇ8sJ8Q229";
    final byte[] goldenInner =
        Base64.getDecoder()
            .decode(
                "TlJUMAAAhip9dwddTSP/bBJh2wJ4EQBGAAAAAAAAAKR1QHlvRgYTAg0MaXJvaGEuY3Vz"
                    + "dG9tNy8AAAAAAAAATlJUMAAAa4aQKnVgBkjRhtUs1mKyKQAHAAAAAAAAAHyq8cODqNl9"
                    + "AgYFBG51bGw=");
    final byte[] goldenOuter =
        Base64.getDecoder()
            .decode(
                "TlJUMAAAhip9dwddTSP/bBJh2wJ4EQCbAQAAAAAAALCrZ8MezzEIAg0MaXJvaGEuY3Vz"
                    + "dG9tiwODAQAAAAAAAE5SVDAAAGuGkCp1YAZI0YbVLNZisikAWwEAAAAAAACZEpUZ4kC1"
                    + "VwLZAtcC1QJ7IlByb3Bvc2UiOnsiYWNjb3VudCI6InRlc3RR776M776T776bQVda776M"
                    + "RXfvvpXvvblCRu++jUzvvoNzUmlSYe++mHpia+++mO++l+++l3njg7HvvbjvvpV3776L"
                    + "OEtXRO+9te+9su++h1lEUkY4776J772344Ow776A7724776FVm56776HOHNKOFEyMjki"
                    + "LCJpbnN0cnVjdGlvbnMiOlsiVGxKVU1BQUFoaXA5ZHdkZFRTUC9iQkpoMndKNEVRQkdB"
                    + "QUFBQUFBQUFLUjFRSGx2UmdZVEFnME1hWEp2YUdFdVkzVnpkRzl0Tnk4QUFBQUFBQUFB"
                    + "VGxKVU1BQUFhNGFRS25WZ0JralJodFVzMW1LeUtRQUhBQUFBQUFBQUFIeXE4Y09EcU5s"
                    + "OUFnWUZCRzUxYkd3PSJdLCJ0cmFuc2FjdGlvbl90dGxfbXMiOm51bGx9fQ==");
    final TransactionPayload goldenPayload =
        payload.toBuilder()
            .setAuthority(goldenAccount)
            .setExecutable(
                Executable.instructions(
                    List.of(TransactionPayloadAdapter.decodeInstructionBox(goldenOuter))))
            .build();
    final byte[] goldenHash =
        NoritoJavaCodecAdapter.verifyCanonicalMultisigProposeExecutable(
            goldenPayload, goldenAccount, List.of(goldenInner));
    assert "2899a33e1a9cd672ec9ded63b45b22fc51e780b61f069297f2b48dec79356b21"
        .equals(toHex(goldenHash))
        : "instruction-vector hash must match the shared Rust batch hash";
  }

  /** The shared Rust vector fixes the lengths before a custom instruction's JSON. */
  private static void javaCodecMatchesSharedCustomInstructionFrame() throws Exception {
    final Map<String, String> vector = sharedInstructionBatchVector();
    final byte[] frame = TransactionPayloadAdapter.encodeCanonicalCustomInstructionJson("null");
    assert vector.get("custom_instruction_frame_hex").equals(toHex(frame))
        : "custom instruction frame must match Rust";
    final InstructionBox instruction = InstructionBox.fromWirePayload("iroha.custom", frame);
    assert "null".equals(TransactionPayloadAdapter.decodeCanonicalCustomInstructionJson(instruction))
        : "custom instruction JSON must round-trip";
    final byte[] encoded = NoritoJavaCodecAdapter.encodeInstructionBox(instruction);
    assert vector
            .get("instruction_batch_hash_hex")
            .equals(toHex(NoritoJavaCodecAdapter.hashCanonicalInstructionBoxes(List.of(encoded))))
        : "instruction batch hash must match Rust";

    final InstructionBox redundant =
        InstructionBox.fromWirePayload(
            "iroha.custom", hexToBytes(vector.get("rejected_extra_length_custom_frame_hex")));
    boolean refused = false;
    try {
      TransactionPayloadAdapter.decodeCanonicalCustomInstructionJson(redundant);
    } catch (final IllegalArgumentException expected) {
      refused = true;
    }
    assert refused : "a redundant JSON length must be refused, as Rust refuses it";
  }

  private static Map<String, String> sharedInstructionBatchVector() throws Exception {
    final String name = "fixtures/multisig/instruction_batch_hash_v1.json";
    Path directory = Paths.get("").toAbsolutePath();
    while (directory != null && !Files.isRegularFile(directory.resolve(name))) {
      directory = directory.getParent();
    }
    assert directory != null : name + " was not found";
    final Map<?, ?> document =
        (Map<?, ?>)
            JsonParser.parse(
                new String(
                    Files.readAllBytes(directory.resolve(name)),
                    StandardCharsets.UTF_8));
    assert "iroha.multisig.instruction-batch-hash.v1".equals(document.get("schema"));
    final Map<String, String> vector = new LinkedHashMap<>();
    for (final Map.Entry<?, ?> entry : document.entrySet()) {
      vector.put(String.valueOf(entry.getKey()), String.valueOf(entry.getValue()));
    }
    return vector;
  }

  private static InstructionBox multisigCustomInstruction(
      final String variant, final Map<String, Object> body) {
    final Map<String, Object> root = new LinkedHashMap<>();
    root.put(variant, body);
    final String canonical = JsonValue.parse(JsonEncoder.encode(root)).canonicalJson();
    return InstructionBox.fromWirePayload(
        "iroha.custom", TransactionPayloadAdapter.encodeCanonicalCustomInstructionJson(canonical));
  }

  private static void javaSignedTairaTransferRoundTripsAuthorityAndDestination()
      throws Exception {
    final String authority = sampleAuthority((byte) 0x39);
    final String destination = sampleAuthority((byte) 0x3A);
    assert AccountAddress.detectI105Discriminant(authority)
            == TairaTestnetProfile.I105_DISCRIMINANT
        : "signed transfer authority must use Taira 369";
    assert AccountAddress.detectI105Discriminant(destination)
            == TairaTestnetProfile.I105_DISCRIMINANT
        : "signed transfer destination must use Taira 369";

    final InstructionBox transfer =
        TransferWirePayloadEncoder.encodeAssetTransfer(
            DS_ASSET_DEFINITION_ID + "#" + authority, "10", destination);
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList()))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(authority)
            .setCreationTimeMs(1_735_369_000_000L)
            .setExecutable(Executable.instructions(List.of(transfer)))
            .build();
    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final SignedTransaction signed =
        new SignedTransaction(
            adapter.encodeTransaction(payload),
            fill(0x44, 64),
            AuthorityWitness.single(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x39)),
            adapter.schemaName());

    final SignedTransaction decodedSigned =
        SignedTransactionEncoder.decodeVersioned(SignedTransactionEncoder.encodeVersioned(signed));
    final TransactionPayload decodedPayload =
        adapter.decodeTransaction(decodedSigned.encodedPayload());
    assert authority.equals(decodedPayload.authority())
        : "signed transfer authority must preserve exact Taira I105";
    final InstructionBox decodedInstruction = decodedPayload.executable().instructions().get(0);
    assert decodedInstruction.payload() instanceof InstructionBox.WirePayload
        : "signed transfer instruction must retain its wire payload";
    final TransferWirePayloadEncoder.DecodedAssetTransfer decodedTransfer =
        TransferWirePayloadEncoder.decodeAssetTransferPayload(
            ((InstructionBox.WirePayload) decodedInstruction.payload()).payloadBytes(),
            TairaTestnetProfile.I105_DISCRIMINANT);
    assert (DS_ASSET_DEFINITION_ID + "#" + authority).equals(decodedTransfer.assetId())
        : "signed transfer asset owner must preserve exact Taira I105";
    assert destination.equals(decodedTransfer.destinationAccountId())
        : "signed transfer destination must preserve exact Taira I105";
  }

  private static void javaCodecEncodesTypedFeePayment() throws NoritoException {
    final FeePaymentIntent feePayment =
        FeePaymentIntent.authority(
            Collections.singletonList(
                new FeeChargeLimit(
                    FeeChargeKind.PIPELINE_GAS,
                    "7EAD8EFYUx1aVKZPUU1fyKvr8dF1",
                    "1000")),
            1000L);
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(org.hyperledger.iroha.android.model.FeePaymentIntent.authority(java.util.Collections.emptyList()))
            .setFeePayment(feePayment)
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x08))
            .setCreationTimeMs(1_735_333_333_123L)
            .setExecutable(Executable.ivm(new byte[] {0x05}))
            .putMetadata("checked", JsonValue.bool(true))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert feePayment.equals(decoded.feePayment()) : "fee payment must round-trip";
    assert !decoded.metadata().containsKey("gas_asset_id") : "legacy gas_asset_id must be absent";
    assert !decoded.metadata().containsKey("gas_limit") : "legacy gas_limit must be absent";
    assert JsonValue.bool(true).equals(decoded.metadata().get("checked"))
        : "boolean metadata must round-trip";

    final Map<String, String> rawMetadata = rawMetadata(encoded);
    assert "true".equals(rawMetadata.get("checked")) : "checked metadata must remain boolean";
  }

  private static void javaCodecEncodesAccountIdAuthority() throws NoritoException {
    final byte[] publicKey = TestEd25519Keys.publicKey(0x3A);
    final AccountAddress address;
    final String i105;
    try {
      address = AccountAddress.fromAccount(publicKey, "ed25519");
      i105 = address.toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalStateException("Failed to build authority address", ex);
    }
    final String authority = i105;
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(authority)
            .setCreationTimeMs(1_735_000_000_456L)
            .setExecutable(Executable.ivm(new byte[] {0x01, 0x02, 0x03}))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert authority.equals(decoded.authority()) : "AccountId authority must round-trip";
    final NoritoDecoder decoder = canonicalDecoder(encoded);
    readField(decoder, "payload.network_id");
    final byte[] authorityField = readField(decoder, "payload.authority");
    assertCommitmentAuthority(authorityField, authority, address);
    assert AuthorityWitness.single(SigningAlgorithm.ED25519, publicKey)
            .binds(sdkAccountAddress(address))
        : "The controller key must hash to the authority commitment";
  }

  /** The authority field is the raw 50-byte account commitment and nothing else. */
  private static void assertCommitmentAuthority(
      final byte[] authorityField, final String authority, final AccountAddress address)
      throws NoritoException {
    final byte[] commitment =
        decodeFieldPayload(authorityField, RAW_BYTE_VECTOR_ADAPTER, "payload.authority");
    assert commitment.length == 50 : "Account commitment must be exactly 50 bytes";
    assert Arrays.equals(address.canonicalBytes(), commitment)
        : "Authority field must carry the canonical account commitment";
    assert Arrays.equals(TransferWirePayloadEncoder.encodeAccountIdPayload(authority), authorityField)
        : "Authority field must equal the Rust-pinned AccountId payload";
  }

  private static org.hyperledger.iroha.sdk.address.AccountAddress sdkAccountAddress(
      final AccountAddress address) {
    try {
      return org.hyperledger.iroha.sdk.address.AccountAddress.fromCanonicalBytes(
          address.canonicalBytes());
    } catch (final org.hyperledger.iroha.sdk.address.AccountAddressException ex) {
      throw new IllegalStateException("Failed to read the canonical account commitment", ex);
    }
  }

  private static void javaCodecEncodesMultisigAuthority() throws NoritoException {
    final byte[] memberKeyA = TestEd25519Keys.publicKey(0x11);
    final byte[] memberKeyB = TestEd25519Keys.publicKey(0x22);
    final AccountAddress.MultisigMemberPayload memberA =
        AccountAddress.MultisigMemberPayload.of(0x01, 1, memberKeyA);
    final AccountAddress.MultisigMemberPayload memberB =
        AccountAddress.MultisigMemberPayload.of(0x01, 2, memberKeyB);
    final AccountAddress.MultisigPolicyPayload policy =
        AccountAddress.MultisigPolicyPayload.of(1, 2, listOf(memberA, memberB));
    final AccountAddress address;
    final String i105;
    try {
      address = AccountAddress.fromMultisigPolicy(policy);
      i105 = address.toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalStateException("Failed to build multisig authority address", ex);
    }
    final String authority = i105;
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(authority)
            .setCreationTimeMs(1_735_000_000_456L)
            .setExecutable(Executable.ivm(new byte[] {0x04, 0x05, 0x06}))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert authority.equals(decoded.authority()) : "Multisig authority must round-trip";

    final NoritoDecoder decoder = canonicalDecoder(encoded);
    readField(decoder, "payload.network_id");
    final byte[] authorityField = readField(decoder, "payload.authority");
    assertCommitmentAuthority(authorityField, authority, address);

    // The policy is carried once, by the witness, with its members in unsigned public-key order:
    // seed 0x22 (a09a...) before seed 0x11 (d04a...).
    final AuthorityWitness witness =
        AuthorityWitness.multisig(
            1,
            2,
            Arrays.asList(
                new AuthorityWitnessMember(SigningAlgorithm.ED25519, memberKeyB, 2),
                new AuthorityWitnessMember(SigningAlgorithm.ED25519, memberKeyA, 1)));
    assert witness.binds(sdkAccountAddress(address))
        : "The witness policy must hash to the authority commitment";
    final byte[] witnessField = AuthorityWitnessCodec.encode(witness);
    assert witness.equals(AuthorityWitnessCodec.decode(witnessField))
        : "The authority witness must round-trip";
    final NoritoDecoder witnessDecoder = canonicalDecoder(witnessField);
    final long witnessTag = NoritoAdapters.uint(32).decode(witnessDecoder);
    assert witnessTag == 1L : "AuthorityWitness tag must be Multisig";
    final byte[] policyField = readField(witnessDecoder, "authority_witness.policy");
    assert witnessDecoder.remaining() == 0 : "Authority witness must contain only the policy payload";

    final NoritoDecoder policyDecoder = canonicalDecoder(policyField);
    final int version =
        Math.toIntExact(
            decodeFieldPayload(
                readField(policyDecoder, "authority_witness.policy.version"),
                NoritoAdapters.uint(8),
                "authority_witness.policy.version"));
    final int threshold =
        Math.toIntExact(
            decodeFieldPayload(
                readField(policyDecoder, "authority_witness.policy.threshold"),
                NoritoAdapters.uint(16),
                "authority_witness.policy.threshold"));
    assert version == 1 : "Multisig policy version must round-trip";
    assert threshold == 2 : "Multisig policy threshold must round-trip";
    final byte[] membersField = readField(policyDecoder, "authority_witness.policy.members");
    assert policyDecoder.remaining() == 0 : "Multisig policy payload must contain only the policy fields";
    final NoritoDecoder memberListDecoder = canonicalDecoder(membersField);
    final long memberCount =
        memberListDecoder.readLength(false);
    assert memberCount == 2L : "Multisig policy member count must round-trip";

    assertMultisigMember(memberListDecoder, memberKeyB, 2, "member[0]");
    assertMultisigMember(memberListDecoder, memberKeyA, 1, "member[1]");
    assert memberListDecoder.remaining() == 0 : "Multisig member list must contain only members";
  }



  /**
   * A multisig authority's bundle names each signer by its member index in the carried witness
   * policy ({@code specs/account_id_commitment.md} sections 5.2 and 5.4): an entry is {@code
   * (member: u16, signature)}, the member keys travel once in the fourth field, and the primary
   * signature is the first entry's.
   */
  private static void javaCodecEncodesMultisigSignatures() throws Exception {
    final byte[] mlDsaPublicKey =
        fill(0x5A, MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH);
    final AuthorityWitness witness =
        AuthorityWitness.multisig(
            1,
            2,
            Arrays.asList(
                new AuthorityWitnessMember(
                    SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x33), 1),
                new AuthorityWitnessMember(
                    SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x11), 1),
                new AuthorityWitnessMember(SigningAlgorithm.ML_DSA, mlDsaPublicKey, 1)));
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(witnessAuthority(witness))
            .setCreationTimeMs(1_735_000_000_789L)
            .setExecutable(Executable.ivm(new byte[] {0x0A, 0x0B}))
            .build();
    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encodedPayload = adapter.encodeTransaction(payload);

    final MultisigSignature sigA = new MultisigSignature(0, fill(0x22, 64));
    final MultisigSignature sigB = new MultisigSignature(1, fill(0x44, 64));
    final MultisigSignature sigC =
        new MultisigSignature(2, fill(0x66, SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH));
    final MultisigSignatures multisig =
        MultisigSignatures.of(Arrays.asList(sigA, sigB, sigC));
    final byte[] signature = sigA.signature();

    final SignedTransaction withMultisig =
        SignedTransaction.builder()
            .setEncodedPayload(encodedPayload)
            .setSignature(signature)
            .setAuthorityWitness(witness)
            .setSchemaName(adapter.schemaName())
            .setMultisigSignatures(multisig)
            .build();
    final byte[] encodedSigned = SignedTransactionEncoder.encode(withMultisig);
    final SignedTransaction decodedSigned = SignedTransactionEncoder.decode(encodedSigned);
    assert Arrays.equals(encodedPayload, decodedSigned.encodedPayload())
        : "Decoded signed payload must match";
    assert Arrays.equals(signature, decodedSigned.signature()) : "Decoded signature must match";
    assert witness.equals(decodedSigned.authorityWitness()) : "Decoded witness must match";
    final MultisigSignatures decodedMultisig =
        decodedSigned
            .multisigSignatures()
            .orElseThrow(() -> new IllegalStateException("Decoded multisig bundle missing"));
    assert decodedMultisig.getSignatures().size() == 3 : "Decoded multisig count must match";
    assert decodedMultisig.getSignatures().get(0).member == 0
        : "Decoded first multisig member must match";
    assert Arrays.equals(sigB.signature(), decodedMultisig.getSignatures().get(1).signature())
        : "Decoded second multisig signature must match";
    assert decodedMultisig.getSignatures().get(2).member == 2
        : "Decoded ML-DSA multisig member must match";
    assert Arrays.equals(encodedSigned, SignedTransactionEncoder.encode(decodedSigned))
        : "Decoded signed transaction must re-encode canonically";

    final byte[] versioned = SignedTransactionEncoder.encodeVersioned(withMultisig);
    final SignedTransaction decodedVersioned = SignedTransactionEncoder.decodeVersioned(versioned);
    assert Arrays.equals(encodedPayload, decodedVersioned.encodedPayload())
        : "Decoded versioned signed payload must match";
    assert Arrays.equals(signature, decodedVersioned.signature())
        : "Decoded versioned signature must match";

    final NoritoDecoder decoder = canonicalDecoder(encodedSigned);
    readField(decoder, "signed.signature");
    readField(decoder, "signed.payload");
    final byte[] multisigField = readField(decoder, "signed.multisig_signatures");
    final byte[] witnessField = readField(decoder, "signed.authority_witness");
    assert decoder.remaining() == 0 : "Signed transaction payload should not have trailing bytes";
    assert Arrays.equals(witnessField, AuthorityWitnessCodec.encode(witness))
        : "The fourth field must carry the bare authority witness";
    final byte[] multisigPayload =
        decodeOptionPayload(multisigField, "signed.multisig_signatures")
            .orElseThrow(() -> new IllegalStateException("multisig payload missing"));
    final NoritoDecoder bundleDecoder = canonicalDecoder(multisigPayload);
    final byte[] entries = readField(bundleDecoder, "signed.multisig_signatures.signatures");
    assert bundleDecoder.remaining() == 0 : "Multisig bundle should carry only its entries";

    final NoritoDecoder multisigDecoder = canonicalDecoder(entries);
    final long count = multisigDecoder.readLength(false);
    assert count == 3 : "Expected three multisig signatures";
    final boolean compact = multisigDecoder.compactLenActive();
    final byte[] firstPayload = readSequenceElement(multisigDecoder, compact, "multisig[0]");
    final NoritoDecoder firstDecoder = canonicalDecoder(firstPayload);
    assertMultisigSignaturePayload(firstDecoder, sigA, "multisig[0]");
    assert firstDecoder.remaining() == 0 : "multisig[0] payload should not have trailing bytes";

    final byte[] secondPayload = readSequenceElement(multisigDecoder, compact, "multisig[1]");
    final NoritoDecoder secondDecoder = canonicalDecoder(secondPayload);
    assertMultisigSignaturePayload(secondDecoder, sigB, "multisig[1]");
    assert secondDecoder.remaining() == 0 : "multisig[1] payload should not have trailing bytes";

    final byte[] thirdPayload = readSequenceElement(multisigDecoder, compact, "multisig[2]");
    final NoritoDecoder thirdDecoder = canonicalDecoder(thirdPayload);
    assertMultisigSignaturePayload(thirdDecoder, sigC, "multisig[2]");
    assert thirdDecoder.remaining() == 0 : "multisig[2] payload should not have trailing bytes";
    assert multisigDecoder.remaining() == 0 : "Multisig payload should not have trailing bytes";

    // An all-zero ML-DSA-65 member signature is refused when the transaction is decoded.
    final byte[] encodedMlDsaSignature = encodeByteVector(sigC.signature());
    final byte[] encodedAllZeroMlDsaSignature =
        encodeByteVector(new byte[SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH]);
    assert encodedMlDsaSignature.length == encodedAllZeroMlDsaSignature.length;
    final byte[] allZeroMlDsa = Arrays.copyOf(encodedSigned, encodedSigned.length);
    final int mlDsaOffset = indexOf(allZeroMlDsa, encodedMlDsaSignature);
    assert mlDsaOffset >= 0 : "Encoded ML-DSA multisig signature must be present";
    System.arraycopy(
        encodedAllZeroMlDsaSignature,
        0,
        allZeroMlDsa,
        mlDsaOffset,
        encodedAllZeroMlDsaSignature.length);
    expectNoritoFailure(() -> SignedTransactionEncoder.decode(allZeroMlDsa));
  }

  /**
   * Multisig members of every curve beyond Ed25519 and ML-DSA-65 are carried with Rust's algorithm
   * tags (crates/iroha_crypto/src/algorithm.rs: secp256k1 = 1, BLS normal = 2, BLS small = 3,
   * ML-DSA-87 = 11, Aigis-Sig2-SM3 = 12) in the authority witness and survive a signed-transaction
   * round trip with their bundle entries. An unassigned tag is refused.
   */
  private static void javaCodecRoundTripsMultisigSignaturesOfEveryCompactCurve()
      throws Exception {
    // A policy lists its members by algorithm name.
    final SigningAlgorithm[] algorithms = {
      SigningAlgorithm.AIGIS_SIG2_SM3,
      SigningAlgorithm.BLS_NORMAL,
      SigningAlgorithm.BLS_SMALL,
      SigningAlgorithm.ML_DSA_87,
      SigningAlgorithm.SECP256K1,
    };
    // {curve id, algorithm tag, public-key bytes, signature bytes}
    final int[][] curves = {
      {0x11, 12, 1_312, 2_445},
      {0x03, 2, 48, 96},
      {0x05, 3, 96, 48},
      {0x10, 11, 2_592, 4_627},
      {0x04, 1, 33, 64},
    };
    final List<AuthorityWitnessMember> members = new java.util.ArrayList<>();
    final List<MultisigSignature> signatures = new java.util.ArrayList<>();
    for (int index = 0; index < curves.length; index++) {
      final int[] curve = curves[index];
      assert algorithms[index].getBridgeCode() == curve[1]
          : "curve " + curve[0] + " must use Rust algorithm tag " + curve[1];
      assert algorithms[index].getWireName().equals(PublicKeyCodecKt.algorithmForCurveId(curve[0]))
          : "curve " + curve[0] + " must name its algorithm";
      final byte[] key =
          NativeSignerBridge.keypairFromSeed(algorithms[index], fill(0x30 + curve[0], 32))
              .getSecond();
      assert key.length == curve[2] : "curve " + curve[0] + " public-key length";
      members.add(new AuthorityWitnessMember(algorithms[index], key, 1));
      signatures.add(new MultisigSignature(index, fill(0x60 + curve[0], curve[3])));
    }
    final AuthorityWitness witness = AuthorityWitness.multisig(1, 1, members);
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(witnessAuthority(witness))
            .setCreationTimeMs(1_735_000_000_790L)
            .setExecutable(Executable.ivm(new byte[] {0x0C, 0x0D}))
            .build();
    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encodedPayload = adapter.encodeTransaction(payload);
    final SignedTransaction signed =
        SignedTransaction.builder()
            .setEncodedPayload(encodedPayload)
            .setSignature(signatures.get(0).signature())
            .setAuthorityWitness(witness)
            .setSchemaName(adapter.schemaName())
            .setMultisigSignatures(MultisigSignatures.of(signatures))
            .build();
    final byte[] encodedSigned = SignedTransactionEncoder.encode(signed);
    final SignedTransaction decodedSigned = SignedTransactionEncoder.decode(encodedSigned);
    final List<MultisigSignature> decoded =
        decodedSigned
            .multisigSignatures()
            .orElseThrow(() -> new IllegalStateException("Decoded multisig bundle missing"))
            .getSignatures();
    final List<AuthorityWitnessMember> decodedMembers =
        ((AuthorityWitness.Multisig) decodedSigned.authorityWitness()).getMembers();
    assert decoded.size() == curves.length : "Decoded multisig count must match";
    for (int index = 0; index < curves.length; index++) {
      final MultisigSignature expected = signatures.get(index);
      final MultisigSignature actual = decoded.get(index);
      assert actual.member == expected.member : "multisig[" + index + "] member mismatch";
      assert decodedMembers.get(index).algorithm == algorithms[index]
          : "member[" + index + "] algorithm mismatch";
      assert Arrays.equals(decodedMembers.get(index).key(), members.get(index).key())
          : "member[" + index + "] public key mismatch";
      assert Arrays.equals(actual.signature(), expected.signature())
          : "multisig[" + index + "] signature mismatch";
    }
    assert Arrays.equals(
            encodedSigned,
            SignedTransactionEncoder.encode(SignedTransactionEncoder.decode(encodedSigned)))
        : "Decoded multisig transaction must re-encode canonically";

    for (final int unassignedCurve : new int[] {0x06, 0x09, 0x12}) {
      assert PublicKeyCodecKt.algorithmForCurveId(unassignedCurve) == null
          : "curve " + unassignedCurve + " has no algorithm and must be refused";
    }
    boolean refused = false;
    try {
      SigningAlgorithm.fromBridgeCode(13);
    } catch (final IllegalArgumentException expected) {
      refused = true;
    }
    assert refused : "algorithm tag 13 is unassigned and must be refused";
    // The Aigis member comes first, so its framed algorithm tag 12 is the first one; tag 13 must
    // not decode.
    final byte[] witnessBytes = AuthorityWitnessCodec.encode(witness);
    final int aigisTag = indexOf(witnessBytes, new byte[] {4, 12, 0, 0, 0}) + 1;
    assert aigisTag > 0 : "Encoded Aigis member algorithm tag must be present";
    final byte[] unassignedTag = Arrays.copyOf(encodedSigned, encodedSigned.length);
    unassignedTag[encodedSigned.length - witnessBytes.length + aigisTag] = 13;
    expectNoritoFailure(() -> SignedTransactionEncoder.decode(unassignedTag));
  }

  private static void javaCodecRejectsMalformedSignedTransactions() throws Exception {
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x12))
            .setCreationTimeMs(1_735_000_001_000L)
            .setExecutable(Executable.ivm(new byte[] {0x01}))
            .build();
    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final SignedTransaction signed =
        new SignedTransaction(
            adapter.encodeTransaction(payload),
            fill(0x66, 64),
            AuthorityWitness.single(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x12)),
            adapter.schemaName());
    final byte[] encoded = SignedTransactionEncoder.encode(signed);

    expectNoritoFailure(() -> SignedTransactionEncoder.decode(new byte[0]));
    expectNoritoFailure(() -> SignedTransactionEncoder.decode(Arrays.copyOf(encoded, 12)));
    final byte[] mutated = Arrays.copyOf(encoded, encoded.length);
    final int optionTag =
        encoded.length - AuthorityWitnessCodec.encode(signed.authorityWitness()).length - 2;
    assert mutated[optionTag] == 0 : "The absent multisig bundle's tag must precede the witness";
    mutated[optionTag] ^= 0x01;
    expectNoritoFailure(() -> SignedTransactionEncoder.decode(mutated));
    // The last byte belongs to the witness key: the substituted key no longer binds the authority.
    final byte[] substitutedKey = Arrays.copyOf(encoded, encoded.length);
    substitutedKey[substitutedKey.length - 1] ^= 0x01;
    expectNoritoFailure(
        () -> SignedTransactionEncoder.encode(SignedTransactionEncoder.decode(substitutedKey)));
    expectNoritoFailure(() -> SignedTransactionEncoder.decodeVersioned(new byte[0]));
    expectNoritoFailure(() -> SignedTransactionEncoder.decodeVersioned(new byte[] {0x02}));
  }

  private static void javaCodecEncodesNetworkIdLayout() throws NoritoException {
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x03))
            .setCreationTimeMs(1_735_000_000_789L)
            .setExecutable(Executable.ivm(new byte[] {0x01}))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final NoritoDecoder decoder = canonicalDecoder(encoded);
    final byte[] networkIdField = readField(decoder, "payload.network_id");
    final NoritoDecoder domainDecoder = canonicalDecoder(networkIdField);
    assert NoritoAdapters.uint(32).decode(domainDecoder) == 0L
        : "ordinary transaction must encode TransactionDomain::Network";
    final byte[] networkHashField = readField(domainDecoder, "payload.network_id.value");
    assert domainDecoder.remaining() == 0 : "TransactionDomain must not have trailing bytes";
    assert Arrays.equals(TEST_NETWORK_ID.bytes(), networkHashField)
        : "NetworkId must encode as the transparent 32-byte genesis hash";
  }

  @Test
  public void transactionPayloadAdapterRejectsLegacyChainIdArchive() throws NoritoException {
    rejectsLegacyChainIdArchive();
  }

  private static void rejectsLegacyChainIdArchive() throws NoritoException {
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x43))
            .setCreationTimeMs(1_735_000_000_790L)
            .setExecutable(Executable.ivm(new byte[] {0x01}))
            .build();
    final NoritoJavaCodecAdapter adapter =
        new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] canonical = adapter.encodeTransaction(payload);
    final NoritoDecoder decoder = canonicalDecoder(canonical);
    final byte[][] fields = new byte[9][];
    for (int index = 0; index < fields.length; index++) {
      fields[index] = readField(decoder, "payload[" + index + "]");
    }
    assert decoder.remaining() == 0 : "Canonical payload must contain exactly nine fields";

    final NoritoEncoder legacyChainId = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    NoritoAdapters.stringAdapter().encode(legacyChainId, TEST_NETWORK_ID.literal());
    fields[0] = legacyChainId.toByteArray();
    final byte[] legacyArchive = assemblePayload(NoritoCodec.DEFAULT_FLAGS, fields);

    expectNoritoFailure(() -> adapter.decodeTransaction(legacyArchive));
  }

  private static void javaCodecSupportsInstructionsVariant() throws NoritoException {
    final byte[] wirePayloadA =
        NoritoCodec.encode("wire-A", "iroha.test.WirePayload", NoritoAdapters.stringAdapter());
    final byte[] wirePayloadB =
        NoritoCodec.encode("wire-B", "iroha.test.WirePayload", NoritoAdapters.stringAdapter());
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(org.hyperledger.iroha.android.model.FeePaymentIntent.authority(java.util.Collections.emptyList()))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x04))
            .setCreationTimeMs(1_735_111_111_000L)
            .setExecutable(
                Executable.instructions(
                    listOf(
                        InstructionBox.fromWirePayload("iroha.custom.a", wirePayloadA),
                        InstructionBox.fromWirePayload("iroha.custom.b", wirePayloadB))))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert decoded.executable().isInstructions() : "Executable should decode as instructions";
    assert decoded.executable().instructions().size() == payload.executable().instructions().size()
        : "Instruction count must match";
    final List<InstructionBox> decodedInstructions = decoded.executable().instructions();
    assert decodedInstructions.size() == 2 : "Instruction count must match";

    final InstructionBox first = decodedInstructions.get(0);
    assert first.payload() instanceof InstructionBox.WirePayload
        : "First instruction must be wire payload";
    final InstructionBox.WirePayload decodedFirst = (InstructionBox.WirePayload) first.payload();
    assert "iroha.custom.a".equals(decodedFirst.wireName()) : "Wire name must round-trip";
    assert Arrays.equals(wirePayloadA, decodedFirst.payloadBytes())
        : "Wire payload bytes must round-trip";

    final InstructionBox second = decodedInstructions.get(1);
    assert second.payload() instanceof InstructionBox.WirePayload
        : "Second instruction must be wire payload";
    final InstructionBox.WirePayload decodedSecond = (InstructionBox.WirePayload) second.payload();
    assert "iroha.custom.b".equals(decodedSecond.wireName()) : "Wire name must round-trip";
    assert Arrays.equals(wirePayloadB, decodedSecond.payloadBytes())
        : "Wire payload bytes must round-trip";
  }

  private static void javaCodecSupportsWireInstructionPayloads() throws NoritoException {
    final byte[] wirePayload =
        NoritoCodec.encode("wire-payload", "iroha.test.WirePayload", NoritoAdapters.stringAdapter());
    final InstructionBox wireInstruction =
        InstructionBox.fromWirePayload("iroha.custom", wirePayload);

    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(org.hyperledger.iroha.android.model.FeePaymentIntent.authority(java.util.Collections.emptyList()))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x05))
            .setCreationTimeMs(1_735_111_111_123L)
            .setExecutable(Executable.instructions(listOf(wireInstruction)))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    final InstructionBox decodedBox = decoded.executable().instructions().get(0);
    assert decodedBox.payload() instanceof InstructionBox.WirePayload
        : "Wire payload instructions must decode to wire payloads";
    final InstructionBox.WirePayload decodedWire = (InstructionBox.WirePayload) decodedBox.payload();
    assert "iroha.custom".equals(decodedWire.wireName()) : "Wire name must round-trip";
    assert Arrays.equals(wirePayload, decodedWire.payloadBytes())
        : "Wire payload bytes must round-trip";
  }

  private static void javaCodecSupportsContractCallVariant() throws NoritoException {
    final byte[] expectedCodeHash = fill(0x31, 32);
    final byte[] arguments = new byte[] {0x4B, 0x4F, 0x54, 0x4F};
    final ContractInvocation invocation =
        new ContractInvocation(
            sampleContractAddress(), expectedCodeHash, "invoke", arguments);
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 10_000L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x09))
            .setCreationTimeMs(1_735_444_444_123L)
            .setContractCall(invocation)
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert decoded.executable().isContractCall() : "Executable should decode as ContractCall";
    assert invocation.equals(decoded.executable().contractInvocation())
        : "Contract invocation must round-trip";

    final NoritoDecoder executableDecoder = canonicalDecoder(executableField(encoded));
    assert NoritoAdapters.uint(32).decode(executableDecoder) == 1L
        : "ContractCall must preserve executable tag 1";
    final byte[] invocationField = readField(executableDecoder, "payload.executable.contract_call");
    assert executableDecoder.remaining() == 0 : "ContractCall executable has trailing bytes";

    final NoritoDecoder invocationDecoder = canonicalDecoder(invocationField);
    final String decodedAddress =
        decodeFieldPayload(
            readField(invocationDecoder, "contract_call.contract_address"),
            NoritoAdapters.stringAdapter(),
            "contract_call.contract_address");
    final byte[] decodedHash =
        decodeFieldPayload(
            readField(invocationDecoder, "contract_call.expected_code_hash"),
            NoritoAdapters.fixedBytes(32),
            "contract_call.expected_code_hash");
    final String decodedEntrypoint =
        decodeFieldPayload(
            readField(invocationDecoder, "contract_call.entrypoint"),
            NoritoAdapters.stringAdapter(),
            "contract_call.entrypoint");
    final Optional<byte[]> decodedArguments =
        decodeFieldPayload(
            readField(invocationDecoder, "contract_call.arguments"),
            NoritoAdapters.option(RAW_BYTE_VECTOR_ADAPTER),
            "contract_call.arguments");
    assert invocationDecoder.remaining() == 0 : "ContractInvocation has trailing bytes";
    assert sampleContractAddress().equals(decodedAddress) : "Contract address layout must match";
    assert Arrays.equals(expectedCodeHash, decodedHash) : "Code hash must be raw fixed32 bytes";
    assert "invoke".equals(decodedEntrypoint) : "Entrypoint layout must match";
    assert decodedArguments.isPresent() && Arrays.equals(arguments, decodedArguments.get())
        : "Arguments must use Option<raw Vec<u8>> layout";
  }

  private static void javaCodecSupportsMixedBatchVariant() throws NoritoException {
    final InstructionBox first =
        InstructionBox.fromWirePayload(
            "iroha.batch.first",
            NoritoCodec.encode("first", "iroha.test.Batch", NoritoAdapters.stringAdapter()));
    final InstructionBox last =
        InstructionBox.fromWirePayload(
            "iroha.batch.last",
            NoritoCodec.encode("last", "iroha.test.Batch", NoritoAdapters.stringAdapter()));
    final ContractInvocation invocation =
        new ContractInvocation(sampleContractAddress(), fill(0x41, 32), "run", null);
    final List<ExecutableBatchItem> items =
        listOf(
            ExecutableBatchItem.instruction(first),
            ExecutableBatchItem.contractCall(invocation),
            ExecutableBatchItem.instruction(last));
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 10_000L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x0A))
            .setCreationTimeMs(1_735_555_555_123L)
            .setBatch(items)
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final TransactionPayload decoded = adapter.decodeTransaction(encoded);

    assert decoded.executable().isBatch() : "Executable should decode as Batch";
    assert items.equals(decoded.executable().batchItems())
        : "Mixed batch items and order must round-trip";
    assert decoded.executable().requiresTransactionGasLimit()
        : "A mixed contract-call batch requires a signed gas limit";

    final NoritoDecoder executableDecoder = canonicalDecoder(executableField(encoded));
    assert NoritoAdapters.uint(32).decode(executableDecoder) == 4L
        : "Batch must preserve executable tag 4";
    final byte[] batchField = readField(executableDecoder, "payload.executable.batch");
    assert executableDecoder.remaining() == 0 : "Batch executable has trailing bytes";

    final NoritoDecoder batchDecoder = canonicalDecoder(batchField);
    assert batchDecoder.readLength(false) == 3L : "Batch sequence must preserve its item count";
    assertBatchItemTag(batchDecoder, 0L, "batch[0]");
    assertBatchItemTag(batchDecoder, 1L, "batch[1]");
    assertBatchItemTag(batchDecoder, 0L, "batch[2]");
    assert batchDecoder.remaining() == 0 : "Batch sequence has trailing bytes";
  }

  private static void javaCodecRejectsOversizedContractArgumentRecord() throws NoritoException {
    final byte[] arguments = new byte[] {0x4B, 0x4F, 0x54, 0x4F};
    final TransactionPayload payload =
        TransactionPayload.builder()
            .setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 10_000L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x0B))
            .setContractCall(
                new ContractInvocation(
                    sampleContractAddress(), fill(0x61, 32), "run", arguments))
            .build();
    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);
    final byte[] needle = new byte[Long.BYTES + arguments.length];
    writeLittleEndianU64(needle, 0, arguments.length);
    System.arraycopy(arguments, 0, needle, Long.BYTES, arguments.length);
    final int recordOffset = indexOf(encoded, needle);
    assert recordOffset >= 0 : "Encoded argument record must be present";
    writeLittleEndianU64(
        encoded, recordOffset, (long) ContractInvocation.MAX_ARGUMENT_BYTES + 1L);

    expectNoritoFailure(() -> adapter.decodeTransaction(encoded));
  }

  private static void javaCodecEncodesIvmBytecodeLayout() throws NoritoException {
    final byte[] ivmBytes = new byte[] {0x01, 0x02, 0x03, 0x04};
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(FeePaymentIntent.authority(Collections.emptyList(), 1L))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x06))
            .setCreationTimeMs(1_735_222_222_123L)
            .setExecutable(Executable.ivm(ivmBytes))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);

    final NoritoDecoder decoder = canonicalDecoder(encoded);
    readField(decoder, "payload.network_id");
    readField(decoder, "payload.authority");
    readField(decoder, "payload.creation_time_ms");
    final byte[] executableField = readField(decoder, "payload.executable");
    readField(decoder, "payload.time_to_live_ms");
    readField(decoder, "payload.nonce");
    readField(decoder, "payload.fee_payment");
    readField(decoder, "payload.metadata");
    final byte[] attachmentsField = readField(decoder, "payload.attachments");
    assertOptionPayloadEmpty(attachmentsField, "payload.attachments");
    assert decoder.remaining() == 0 : "Payload has trailing bytes";

    final NoritoDecoder execDecoder = canonicalDecoder(executableField);
    final TypeAdapter<Long> uint32 = NoritoAdapters.uint(32);
    final long tag = uint32.decode(execDecoder);
    assert tag == 2L : "Executable should be Ivm";
    final byte[] ivmField = readField(execDecoder, "payload.executable.ivm");
    assert execDecoder.remaining() == 0 : "Executable has trailing bytes";

    final NoritoDecoder ivmDecoder = canonicalDecoder(ivmField);
    final byte[] ivmPayload = readField(ivmDecoder, "payload.executable.ivm.bytes");
    assert ivmDecoder.remaining() == 0 : "IVM bytecode must be sized";
    final byte[] decodedIvm =
        decodeFieldPayload(ivmPayload, RAW_BYTE_VECTOR_ADAPTER, "payload.executable.ivm.bytes");
    assert Arrays.equals(ivmBytes, decodedIvm) : "IVM bytecode bytes should match";
  }

  private static void javaCodecEncodesInstructionLayout() throws NoritoException {
    final byte[] wirePayload =
        NoritoCodec.encode("layout", "iroha.test.Layout", NoritoAdapters.stringAdapter());
    final InstructionBox wireInstruction =
        InstructionBox.fromWirePayload("iroha.custom.layout", wirePayload);
    final TransactionPayload payload =
        TransactionPayload.builder().setFeePayment(org.hyperledger.iroha.android.model.FeePaymentIntent.authority(java.util.Collections.emptyList()))
            .setNetworkId(TEST_NETWORK_ID)
            .setAuthority(sampleAuthority((byte) 0x07))
            .setCreationTimeMs(1_735_222_333_123L)
            .setExecutable(Executable.instructions(listOf(wireInstruction)))
            .build();

    final NoritoJavaCodecAdapter adapter = new NoritoJavaCodecAdapter(TairaTestnetProfile.I105_DISCRIMINANT);
    final byte[] encoded = adapter.encodeTransaction(payload);

    final NoritoDecoder decoder = canonicalDecoder(encoded);
    readField(decoder, "payload.network_id");
    readField(decoder, "payload.authority");
    readField(decoder, "payload.creation_time_ms");
    final byte[] executableField = readField(decoder, "payload.executable");
    readField(decoder, "payload.time_to_live_ms");
    readField(decoder, "payload.nonce");
    readField(decoder, "payload.fee_payment");
    readField(decoder, "payload.metadata");
    final byte[] attachmentsField = readField(decoder, "payload.attachments");
    assertOptionPayloadEmpty(attachmentsField, "payload.attachments");
    assert decoder.remaining() == 0 : "Payload has trailing bytes";

    final NoritoDecoder execDecoder = canonicalDecoder(executableField);
    final TypeAdapter<Long> uint32 = NoritoAdapters.uint(32);
    final long tag = uint32.decode(execDecoder);
    assert tag == 0L : "Executable should be Instructions";
    final byte[] instructionsField = readField(execDecoder, "payload.executable.instructions");
    assert execDecoder.remaining() == 0 : "Executable has trailing bytes";

    final NoritoDecoder listDecoder = canonicalDecoder(instructionsField);
    final long count = listDecoder.readLength(false);
    assert count == 1L : "Instruction list should contain one element";
    final long elementLength = listDecoder.readLength(listDecoder.compactLenActive());
    assert elementLength > 0 : "Instruction element must not be empty";
    if (elementLength > Integer.MAX_VALUE) {
      throw new IllegalArgumentException("Instruction element too large");
    }
    final byte[] elementPayload = listDecoder.readBytes((int) elementLength);
    assert listDecoder.remaining() == 0 : "Instruction list has trailing bytes";

    final NoritoDecoder elementDecoder = canonicalDecoder(elementPayload);
    final byte[] nameField = readField(elementDecoder, "instruction.name");
    final byte[] payloadField = readField(elementDecoder, "instruction.payload");
    assert elementDecoder.remaining() == 0 : "Instruction element has trailing bytes";
    final String decodedName =
        decodeFieldPayload(nameField, NoritoAdapters.stringAdapter(), "instruction.name");
    final byte[] decodedPayload =
        decodeFieldPayload(payloadField, RAW_BYTE_VECTOR_ADAPTER, "instruction.payload");
    assert "iroha.custom.layout".equals(decodedName) : "Instruction name must match wire payload";
    assert Arrays.equals(wirePayload, decodedPayload) : "Instruction payload must match wire bytes";
  }


  private static byte[] readField(final NoritoDecoder decoder, final String field) {
    final long length = decoder.readLength(decoder.compactLenActive());
    if (length > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(field + " length too large: " + length);
    }
    return decoder.readBytes((int) length);
  }

  private static byte[] executableField(final byte[] encoded) {
    final NoritoDecoder decoder = canonicalDecoder(encoded);
    readField(decoder, "payload.network_id");
    readField(decoder, "payload.authority");
    readField(decoder, "payload.creation_time_ms");
    return readField(decoder, "payload.executable");
  }

  private static void assertBatchItemTag(
      final NoritoDecoder batchDecoder, final long expectedTag, final String label) {
    final long elementLength = batchDecoder.readLength(batchDecoder.compactLenActive());
    if (elementLength > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(label + " payload too large");
    }
    final NoritoDecoder itemDecoder =
        canonicalDecoder(batchDecoder.readBytes((int) elementLength));
    final long actualTag = NoritoAdapters.uint(32).decode(itemDecoder);
    assert actualTag == expectedTag : label + " discriminant mismatch";
    final byte[] variantPayload = readField(itemDecoder, label + ".value");
    assert variantPayload.length > 0 : label + " variant payload must be sized";
    assert itemDecoder.remaining() == 0 : label + " has trailing bytes";
  }

  private static <T> void encodeFieldPayload(
      final NoritoEncoder encoder, final TypeAdapter<T> adapter, final T value) {
    final NoritoEncoder fieldEncoder = encoder.childEncoder();
    adapter.encode(fieldEncoder, value);
    final byte[] payload = fieldEncoder.toByteArray();
    final boolean compact = (encoder.flags() & NoritoHeader.COMPACT_LEN) != 0;
    encoder.writeLength(payload.length, compact);
    encoder.writeBytes(payload);
  }

  private static Map<String, String> rawMetadata(final byte[] encoded) {
    final NoritoDecoder payloadDecoder = canonicalDecoder(encoded);
    readField(payloadDecoder, "payload.network_id");
    readField(payloadDecoder, "payload.authority");
    readField(payloadDecoder, "payload.creation_time_ms");
    readField(payloadDecoder, "payload.executable");
    readField(payloadDecoder, "payload.time_to_live_ms");
    readField(payloadDecoder, "payload.nonce");
    readField(payloadDecoder, "payload.fee_payment");
    final byte[] metadataField = readField(payloadDecoder, "payload.metadata");
    final byte[] attachmentsField = readField(payloadDecoder, "payload.attachments");
    assertOptionPayloadEmpty(attachmentsField, "payload.attachments");
    assert payloadDecoder.remaining() == 0 : "Payload has trailing bytes";

    final NoritoDecoder metadataDecoder = canonicalDecoder(metadataField);
    final List<RawMetadataEntry> entries = RAW_METADATA_ADAPTER.decode(metadataDecoder);
    assert metadataDecoder.remaining() == 0 : "Metadata field has trailing bytes";
    final Map<String, String> values = new LinkedHashMap<>();
    for (final RawMetadataEntry entry : entries) {
      values.put(entry.key(), entry.value());
    }
    return values;
  }

  private static final class RawMetadataEntry {
    private final String key;
    private final String value;

    private RawMetadataEntry(final String key, final String value) {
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

  private static final class RawMetadataEntryAdapter implements TypeAdapter<RawMetadataEntry> {
    private static final TypeAdapter<String> RAW_JSON_ADAPTER = new RawJsonAdapter();

    @Override
    public void encode(final NoritoEncoder encoder, final RawMetadataEntry value) {
      encodeFieldPayload(encoder, NoritoAdapters.stringAdapter(), value.key());
      encodeFieldPayload(encoder, RAW_JSON_ADAPTER, value.value());
    }

    @Override
    public RawMetadataEntry decode(final NoritoDecoder decoder) {
      final String key =
          decodeFieldPayload(readField(decoder, "metadata.key"), NoritoAdapters.stringAdapter(), "metadata.key");
      final String value =
          decodeFieldPayload(readField(decoder, "metadata.value"), RAW_JSON_ADAPTER, "metadata.value");
      return new RawMetadataEntry(key, value);
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static final class RawJsonAdapter implements TypeAdapter<String> {
    @Override
    public void encode(final NoritoEncoder encoder, final String value) {
      encodeFieldPayload(encoder, NoritoAdapters.stringAdapter(), value);
    }

    @Override
    public String decode(final NoritoDecoder decoder) {
      return decodeFieldPayload(
          readField(decoder, "metadata.value.json"),
          NoritoAdapters.stringAdapter(),
          "metadata.value.json");
    }

    @Override
    public boolean isSelfDelimiting() {
      return true;
    }
  }

  private static byte[] readSequenceElement(
      final NoritoDecoder decoder, final boolean compact, final String field) {
    final long length = decoder.readLength(compact);
    if (length > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(field + " length too large: " + length);
    }
    return decoder.readBytes((int) length);
  }

  private static byte[] unwrapSizedField(final byte[] payload, final String field) {
    final long innerLen = readU64(payload, 0, field);
    if (innerLen > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(field + " length too large: " + innerLen);
    }
    final int end = Math.toIntExact(8 + innerLen);
    if (payload.length < end) {
      throw new IllegalArgumentException(field + " payload truncated");
    }
    return Arrays.copyOfRange(payload, 8, end);
  }

  private static byte[] assemblePayload(final int flags, final byte[]... fields) {
    final NoritoEncoder encoder = new NoritoEncoder(flags);
    final boolean compact = (flags & NoritoHeader.COMPACT_LEN) != 0;
    for (final byte[] field : fields) {
      encoder.writeLength(field.length, compact);
      encoder.writeBytes(field);
    }
    return encoder.toByteArray();
  }

  private static NoritoDecoder canonicalDecoder(final byte[] payload) {
    return new NoritoDecoder(payload, NoritoCodec.DEFAULT_FLAGS);
  }

  private static long readU64(final byte[] payload, final int offset, final String field) {
    if (offset < 0 || payload.length - offset < 8) {
      throw new IllegalArgumentException(field + " missing u64 payload");
    }
    long value = 0L;
    for (int i = 0; i < 8; i++) {
      value |= ((long) payload[offset + i] & 0xFFL) << (8 * i);
    }
    return value;
  }

  private static long readU32(final byte[] payload, final int offset, final String field) {
    if (offset < 0 || payload.length - offset < 4) {
      throw new IllegalArgumentException(field + " missing u32 payload");
    }
    long value = 0L;
    for (int i = 0; i < 4; i++) {
      value |= ((long) payload[offset + i] & 0xFFL) << (8 * i);
    }
    return value;
  }

  private static int readU16(final byte[] payload, final int offset, final String field) {
    if (offset < 0 || payload.length - offset < 2) {
      throw new IllegalArgumentException(field + " missing u16 payload");
    }
    return (payload[offset] & 0xFF) | ((payload[offset + 1] & 0xFF) << 8);
  }

  private static void assertMultisigMember(
      final NoritoDecoder decoder,
      final byte[] expectedPublicKey,
      final int expectedWeight,
      final String label) {
    final byte[] memberPayload = readSequenceElement(decoder, decoder.compactLenActive(), label);
    final NoritoDecoder memberDecoder = canonicalDecoder(memberPayload);
    final long algorithm =
        decodeFieldPayload(
            readField(memberDecoder, label + ".algorithm"),
            NoritoAdapters.uint(32),
            label + ".algorithm");
    assert algorithm == SigningAlgorithm.ED25519.getBridgeCode() : label + " algorithm must round-trip";
    final byte[] publicKey =
        decodeFieldPayload(
            readField(memberDecoder, label + ".key"), RAW_BYTE_VECTOR_ADAPTER, label + ".key");
    final int weight =
        Math.toIntExact(
            decodeFieldPayload(
                readField(memberDecoder, label + ".weight"),
                NoritoAdapters.uint(16),
                label + ".weight"));
    assert memberDecoder.remaining() == 0 : label + " payload should not have trailing bytes";
    assert Arrays.equals(expectedPublicKey, publicKey) : label + " public key must round-trip";
    assert weight == expectedWeight : label + " weight must round-trip";
  }

  private static <T> T decodeFieldPayload(
      final byte[] payload, final TypeAdapter<T> adapter, final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final T value = adapter.decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalArgumentException(field + ": trailing bytes after field payload");
    }
    return value;
  }

  private static byte[] emitFixtureMetadata(
      final String fixtureName,
      final TransactionPayload payload,
      final NoritoJavaCodecAdapter adapter,
      final String keyAlias)
      throws Exception {
    final byte[] encodedBytes = adapter.encodeTransaction(payload);
    final String payloadBase64 = Base64.getEncoder().encodeToString(encodedBytes);
    final String payloadHashHex = bytesToHex(Blake2b.digest(encodedBytes));
    final SignedTransaction signedTransaction;
    try {
      final IrohaKeyManager keyManager = IrohaKeyManager.withSoftwareProvider();
      final TransactionBuilder builderHelper = new TransactionBuilder(adapter, keyManager);
      signedTransaction =
          builderHelper.encodeAndSign(
              payload, keyAlias, IrohaKeyManager.KeySecurityPreference.SOFTWARE_ONLY);
    } catch (final KeyManagementException | SigningException ex) {
      throw new RuntimeException("Failed to sign " + fixtureName + " fixture", ex);
    }
    final byte[] canonicalSigned = SignedTransactionEncoder.encode(signedTransaction);
    final String signedBase64 = Base64.getEncoder().encodeToString(canonicalSigned);
    final String signedHashHex = SignedTransactionHasher.hashHex(signedTransaction);

    System.out.println("[Fixture] " + fixtureName + ".payload_base64=" + payloadBase64);
    System.out.println("[Fixture] " + fixtureName + ".payload_hash=" + payloadHashHex);
    System.out.println("[Fixture] " + fixtureName + ".signed_base64=" + signedBase64);
    System.out.println("[Fixture] " + fixtureName + ".signed_hash=" + signedHashHex);
    System.out.println("[Fixture] " + fixtureName + ".signed_len=" + canonicalSigned.length);
    return encodedBytes;
  }

  private static String bytesToHex(final byte[] data) {
    final StringBuilder builder = new StringBuilder(data.length * 2);
    for (final byte b : data) {
      builder.append(String.format("%02x", b));
    }
    return builder.toString();
  }

  private static void assertBarePayload(final byte[] encoded) {
    if (encoded.length < 4) {
      return;
    }
    final boolean hasMagic =
        encoded[0] == 'N' && encoded[1] == 'R' && encoded[2] == 'T' && encoded[3] == '0';
    assert !hasMagic : "Encoded payload should be bare (no Norito header)";
  }

  private static <T> List<T> listOf(final T... items) {
    return Arrays.asList(items);
  }

  private static String repeatText(final String value, final int count) {
    final StringBuilder builder = new StringBuilder(value.length() * count);
    for (int index = 0; index < count; index++) {
      builder.append(value);
    }
    return builder.toString();
  }

  private static Map<String, String> mapOf(final String... entries) {
    if (entries.length % 2 != 0) {
      throw new IllegalArgumentException("mapOf requires an even number of arguments");
    }
    final Map<String, String> map = new LinkedHashMap<>();
    for (int i = 0; i < entries.length; i += 2) {
      map.put(entries[i], entries[i + 1]);
    }
    return map;
  }

  private static String witnessAuthority(final AuthorityWitness witness) throws Exception {
    return witness.account().toI105(TairaTestnetProfile.I105_DISCRIMINANT);
  }

  private static String sampleAuthority(final byte fill) {
    try {
      return AccountAddress.fromAccount(TestEd25519Keys.publicKey(fill & 0xff), "ed25519")
          .toI105(TairaTestnetProfile.I105_DISCRIMINANT);
    } catch (final AccountAddress.AccountAddressException ex) {
      throw new IllegalStateException("Failed to build sample authority", ex);
    }
  }

  private static String sampleContractAddress() {
    return "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh";
  }

  private static byte[] fill(final int value, final int length) {
    final byte[] out = new byte[length];
    Arrays.fill(out, (byte) value);
    return out;
  }

  private static byte[] encodeByteVector(final byte[] value) {
    final NoritoEncoder encoder = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    BYTE_VECTOR_ADAPTER.encode(encoder, value);
    return encoder.toByteArray();
  }

  private static int indexOf(final byte[] haystack, final byte[] needle) {
    for (int offset = 0; offset <= haystack.length - needle.length; offset++) {
      boolean matches = true;
      for (int index = 0; index < needle.length; index++) {
        if (haystack[offset + index] != needle[index]) {
          matches = false;
          break;
        }
      }
      if (matches) {
        return offset;
      }
    }
    return -1;
  }

  private static void writeLittleEndianU64(
      final byte[] destination, final int offset, final long value) {
    for (int index = 0; index < Long.BYTES; index++) {
      destination[offset + index] = (byte) (value >>> (8 * index));
    }
  }

  private static byte[] hexToBytes(final String hex) {
    final byte[] bytes = new byte[hex.length() / 2];
    for (int index = 0; index < bytes.length; index++) {
      bytes[index] = (byte) Integer.parseInt(hex.substring(2 * index, 2 * index + 2), 16);
    }
    return bytes;
  }

  private static String toHex(final byte[] bytes) {
    final StringBuilder output = new StringBuilder(bytes.length * 2);
    for (final byte value : bytes) {
      output.append(String.format(java.util.Locale.ROOT, "%02x", value));
    }
    return output.toString();
  }

  private static void expectNoritoFailure(final CheckedNoritoRunnable action) {
    try {
      action.run();
      throw new AssertionError("Expected NoritoException");
    } catch (final NoritoException | org.hyperledger.iroha.sdk.tx.norito.NoritoException expected) {
      assert expected.getMessage() != null : "Norito failure should carry a message";
    } catch (final Exception unexpected) {
      throw new AssertionError("Expected NoritoException", unexpected);
    }
  }

  private interface CheckedNoritoRunnable {
    void run() throws Exception;
  }

  private static java.util.Optional<byte[]> decodeOptionPayload(
      final byte[] payload, final String field) {
    final NoritoDecoder decoder = canonicalDecoder(payload);
    final int tag = decoder.readByte();
    if (tag == 0) {
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException(field + " Option::None has trailing bytes");
      }
      return java.util.Optional.empty();
    }
    if (tag != 1) {
      throw new IllegalArgumentException(field + " invalid Option tag: " + tag);
    }
    final long length = decoder.readLength(decoder.compactLenActive());
    if (length > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(field + " Option payload too large");
    }
    final byte[] inner = decoder.readBytes((int) length);
    if (decoder.remaining() != 0) {
      throw new IllegalArgumentException(field + " Option payload has trailing bytes");
    }
    return java.util.Optional.of(inner);
  }

  private static void assertOptionPayloadEmpty(final byte[] payload, final String field) {
    final java.util.Optional<byte[]> inner = decodeOptionPayload(payload, field);
    assert inner.isEmpty() : field + " must be empty";
  }

  private static void assertMultisigSignaturePayload(
      final NoritoDecoder decoder, final MultisigSignature signature, final String field) {
    final byte[] member = readField(decoder, field + ".member");
    final byte[] signaturePayload =
        BYTE_VECTOR_ADAPTER.decode(canonicalDecoder(readField(decoder, field + ".signature")));
    assert member.length == 2
            && ((member[0] & 0xFF) | ((member[1] & 0xFF) << 8)) == signature.member
        : field + " member index mismatch";
    assert Arrays.equals(signaturePayload, signature.signature())
        : field + " signature payload mismatch";
  }

}
