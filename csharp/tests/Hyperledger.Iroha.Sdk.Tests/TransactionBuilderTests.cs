using System.Net;
using System.Buffers.Binary;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Http;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Numeric;
using Hyperledger.Iroha.Torii;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

public sealed class TransactionBuilderTests
{
    private const string FixtureSeedHex = "616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032";
    private const string FixtureNetworkIdLiteral = "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0";
    private const string FixtureAccountId = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
    private static NetworkId FixtureNetworkId => NetworkId.Parse(FixtureNetworkIdLiteral);
    private static FeePaymentIntent EmptyAuthorityFeePayment =>
        FeePaymentIntent.Authority(Array.Empty<FeeChargeLimit>());

    [Fact]
    public void TransactionBuilderRejectsPaddedTopLevelFields()
    {
        Assert.Throws<FormatException>(() => NetworkId.Parse($" {FixtureNetworkIdLiteral}"));
        Assert.Throws<ArgumentNullException>(() =>
            new TransactionBuilder(null!, FixtureAccountId, EmptyAuthorityFeePayment));
        Assert.Throws<ArgumentException>(() =>
            new TransactionBuilder(FixtureNetworkId, $" {FixtureAccountId}", EmptyAuthorityFeePayment));

        var builder = new TransactionBuilder(FixtureNetworkId, FixtureAccountId, EmptyAuthorityFeePayment);
        Assert.Throws<ArgumentException>(() => builder.SetMetadata(" trace ", JsonValue.Create("abc")));
        Assert.Throws<ArgumentException>(
            () => builder.ReplaceMetadata(
                new Dictionary<string, JsonNode?>
                {
                    [" trace "] = JsonValue.Create("abc"),
                }));
    }

    [Fact]
    public void TransactionEncodingContextRejectsPaddedBoundaryFields()
    {
        Assert.Throws<ArgumentException>(() => new TransactionEncodingContext($" {FixtureAccountId}"));

        var context = new TransactionEncodingContext(FixtureAccountId);
        Assert.Throws<ArgumentNullException>(() => context.EncodeNetworkDomain(null!));
        Assert.Throws<ArgumentException>(() => context.EncodeAccountId($" {FixtureAccountId}"));
        Assert.Throws<ArgumentException>(() => context.EncodeName(" display_name"));
        Assert.Throws<ArgumentException>(() => context.EncodeOptionalString(" memo "));
        Assert.Throws<ArgumentNullException>(() => context.EncodeQuantity(null!));
        Assert.Throws<ArgumentException>(() => context.EncodeAssetDefinitionId(" 62Fk4FPcMuLvW5QjDGNF2a4jAmjM"));
        Assert.Throws<ArgumentException>(() => context.EncodeNftId(" dragon$wonderland.universal"));
        Assert.Throws<ArgumentException>(() => context.EncodeHashLiteral(" " + new string('a', 64)));
        Assert.Throws<ArgumentException>(() => context.EncodeFixedBytesLiteral(" 0x0102", expectedLength: 2));
    }

    [Fact]
    public void TransactionEncodingContextEncodesEveryByteWithoutPerElementDrift()
    {
        var payload = Enumerable.Range(0, 256).Select(static value => (byte)value).ToArray();
        var encoded = new TransactionEncodingContext(FixtureAccountId).EncodeConstVec(payload);

        Assert.Equal(payload.Length * 2 + sizeof(ulong), encoded.Length);
        Assert.Equal((ulong)payload.Length, BinaryPrimitives.ReadUInt64LittleEndian(encoded));
        for (var index = 0; index < payload.Length; index++)
        {
            Assert.Equal(1, encoded[sizeof(ulong) + index * 2]);
            Assert.Equal(payload[index], encoded[sizeof(ulong) + index * 2 + 1]);
        }
    }

    [Fact]
    public void ExecutableBatchEncodingPreservesInstructionCallInstructionOrder()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);
        var instruction = TransactionInstruction.TransferAsset(
            FixtureAssetDefinitionId,
            "1",
            FixtureAccountId);
        var hash = Enumerable.Repeat((byte)0xA5, 32).ToArray();
        var invocation = new TransactionContractInvocation(
            "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh",
            hash,
            "run",
            [1, 2, 3]);
        var encoded = context.EncodeExecutableBatch([
            TransactionBatchEntry.Instruction(instruction),
            TransactionBatchEntry.ContractCall(invocation),
            TransactionBatchEntry.Instruction(instruction),
        ]);

        Assert.Equal(4U, BinaryPrimitives.ReadUInt32LittleEndian(encoded));
        var sequence = ReadField(encoded.AsSpan(sizeof(uint)), out var sequenceConsumed);
        Assert.Equal(encoded.Length - sizeof(uint), sequenceConsumed);
        Assert.Equal(3UL, BinaryPrimitives.ReadUInt64LittleEndian(sequence));
        var cursor = sizeof(ulong);
        var tags = new List<uint>();
        for (var index = 0; index < 3; index++)
        {
            var item = ReadField(sequence.AsSpan(cursor), out var consumed);
            tags.Add(BinaryPrimitives.ReadUInt32LittleEndian(item));
            cursor += consumed;
        }
        Assert.Equal([0U, 1U, 0U], tags);
        Assert.Equal(sequence.Length, cursor);

        hash[0] = 0;
        Assert.Equal(0xA5, invocation.ExpectedCodeHash[0]);

        var emptyArguments = new TransactionContractInvocation(
            "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh",
            Enumerable.Repeat((byte)0xA5, 32).ToArray(),
            "run",
            Array.Empty<byte>());
        Assert.NotNull(emptyArguments.Arguments);
        Assert.Empty(emptyArguments.Arguments!);
    }

    [Fact]
    public void ExecutableBatchBuilderRequiresGasAndEmitsCanonicalJsonShape()
    {
        var invocation = new TransactionContractInvocation(
            "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh",
            Enumerable.Repeat((byte)0x11, 32).ToArray(),
            "run");
        var missingGas = new TransactionBuilder(
            FixtureNetworkId,
            FixtureAccountId,
            EmptyAuthorityFeePayment)
            .AddContractCall(invocation);
        Assert.Throws<InvalidOperationException>(() => missingGas.BuildUnsignedPayload());

        var instruction = TransactionInstruction.TransferAsset(
            FixtureAssetDefinitionId,
            "1",
            FixtureAccountId);
        var payload = new TransactionBuilder(
            FixtureNetworkId,
            FixtureAccountId,
            FeePaymentIntent.Authority(Array.Empty<FeeChargeLimit>(), gasLimit: 100_000))
            .WithExecutableBatch([
                TransactionBatchEntry.Instruction(instruction),
                TransactionBatchEntry.ContractCall(invocation),
                TransactionBatchEntry.Instruction(instruction),
            ])
            .SetCreationTimeMilliseconds(1_736_000_000_000)
            .BuildUnsignedPayload();

        var batch = Assert.IsType<JsonArray>(payload.Executable["Batch"]);
        Assert.Equal(3, batch.Count);
        Assert.NotNull(batch[0]!["Instruction"]);
        Assert.NotNull(batch[1]!["ContractCall"]);
        Assert.NotNull(batch[2]!["Instruction"]);
        Assert.Matches(
            "^hash:[0-9A-F]{64}#[0-9A-F]{4}$",
            batch[1]!["ContractCall"]!["expected_code_hash"]!.GetValue<string>());
        var json = JsonSerializer.Serialize(payload);
        Assert.Contains("\"instructions\":{\"Batch\"", json);
        Assert.DoesNotContain("\"Executable\"", json);
        using var document = JsonDocument.Parse(json);
        var domain = document.RootElement.GetProperty("domain");
        Assert.Equal("network", domain.GetProperty("kind").GetString());
        Assert.Equal(FixtureNetworkIdLiteral, domain.GetProperty("value").GetString());
        Assert.False(document.RootElement.TryGetProperty("chain", out _));
        Assert.False(document.RootElement.TryGetProperty("network_id", out _));
    }

    [Fact]
    public void ContractInvocationRequiresCanonicalV1Bech32mAddress()
    {
        var hash = Enumerable.Repeat((byte)0x11, 32).ToArray();
        var validAddresses = new[]
        {
            "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh",
            "irohac1qyqqqqqqqqqqqzgfpg9scrgwpugpzysnzs23v9ccrydpk8qhfvtnk",
        };
        foreach (var address in validAddresses)
        {
            _ = new TransactionContractInvocation(address, hash, "run");
        }

        var invalidAddresses = new[]
        {
            "abc",
            " irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh",
            "TAIRAC1QYQQQQQQQQQQQQPUTUV64ZHF0A0A4HHLQDJ2LHNWUZQ4XJQDDCYQ8",
            "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8",
            "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyqp",
            "irohac1qyqqqqqqqqqqqzgfpg9scrgwpugpzysnzs23v9ccrydpk8q7ca9ly",
            "irohac1qgqqqqqqqqqqqzgfpg9scrgwpugpzysnzs23v9ccrydpk8qhk43nl",
            "irohac1qyqqqqqqqqqqqzgfpg9scrgwpugpzysnzs23v9ccrydpkk75nd5",
            "irohac1qyqqqqqqqqqqqzgfpg9scrgwpugpzysnzs23v9ccrydpk8p2lc7wy",
        };
        foreach (var address in invalidAddresses)
        {
            Assert.Throws<ArgumentException>(
                () => new TransactionContractInvocation(address, hash, "run"));
        }
    }
    private const string FixtureAssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";

    [Theory]
    [InlineData("swift_transfer_asset_basic")]
    [InlineData("swift_mint_asset_basic")]
    [InlineData("swift_burn_asset_basic")]
    public void SwiftParityDescriptorsRequireCanonicalNetworkIdAndPositiveTtl(
        string fixtureName)
    {
        using var payloadsDocument = JsonDocument.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Fixtures", "swift_parity_payloads.json")));

        var payload = payloadsDocument.RootElement.EnumerateArray()
            .First(candidate => candidate.GetProperty("name").GetString() == fixtureName)
            .GetProperty("payload");
        var networkId = payload.GetProperty("network_id").GetString();

        Assert.Equal(FixtureNetworkIdLiteral, networkId);
        Assert.Equal(FixtureNetworkId, NetworkId.Parse(networkId!));
        Assert.True(payload.GetProperty("time_to_live_ms").GetUInt64() > 0);
        Assert.False(payload.TryGetProperty("chain", out _));
        Assert.False(payload.TryGetProperty("chain_id", out _));
    }

    [Theory]
    [InlineData("swift_transfer_asset_basic")]
    [InlineData("swift_mint_asset_basic")]
    [InlineData("swift_burn_asset_basic")]
    public void BuildSignedMatchesRustOwnedSwiftParityFixtures(string fixtureName)
    {
        var fixturesRoot = Path.Combine(AppContext.BaseDirectory, "Fixtures");
        using var payloadsDocument = JsonDocument.Parse(
            File.ReadAllText(Path.Combine(fixturesRoot, "swift_parity_payloads.json")));
        using var manifestDocument = JsonDocument.Parse(
            File.ReadAllText(Path.Combine(fixturesRoot, "swift_parity_manifest.json")));

        var payload = payloadsDocument.RootElement.EnumerateArray()
            .First(candidate => candidate.GetProperty("name").GetString() == fixtureName)
            .GetProperty("payload");
        var manifest = manifestDocument.RootElement.GetProperty("fixtures").EnumerateArray()
            .First(candidate => candidate.GetProperty("name").GetString() == fixtureName);

        var builder = new TransactionBuilder(
            NetworkId.Parse(payload.GetProperty("network_id").GetString()!),
            payload.GetProperty("authority").GetString()!,
            EmptyAuthorityFeePayment)
            .SetCreationTimeMilliseconds((ulong)payload.GetProperty("creation_time_ms").GetInt64())
            .SetTimeToLiveMilliseconds((ulong)payload.GetProperty("time_to_live_ms").GetInt64())
            .SetNonce((uint)payload.GetProperty("nonce").GetInt32());

        var instruction = payload.GetProperty("executable").GetProperty("Instructions")[0];
        var arguments = instruction.GetProperty("arguments");
        var action = arguments.GetProperty("action").GetString();
        var assetDefinitionId = arguments.GetProperty("asset_definition_id").GetString()!;
        var quantity = arguments.GetProperty("quantity").GetString()!;
        var destination = arguments.GetProperty("destination").GetString()!;

        _ = action switch
        {
            "TransferAsset" => builder.TransferAsset(assetDefinitionId, quantity, destination),
            "MintAsset" => builder.MintAsset(assetDefinitionId, quantity, destination),
            "BurnAsset" => builder.BurnAsset(assetDefinitionId, quantity, destination),
            _ => throw new InvalidOperationException($"Unsupported fixture action `{action}`."),
        };

        var envelope = builder.BuildSigned(Convert.FromHexString(FixtureSeedHex));
        var expectedPayload = Convert.FromBase64String(
            manifest.GetProperty("payload_base64").GetString()!);
        var expectedSigned = Convert.FromBase64String(
            manifest.GetProperty("signed_base64").GetString()!);
        Assert.True(
            envelope.PayloadBytes.SequenceEqual(expectedPayload),
            $"Rust-owned Swift fixture `{fixtureName}` must be regenerated; managed bytes were not blessed.");
        Assert.Equal(
            expectedPayload,
            File.ReadAllBytes(Path.Combine(fixturesRoot, $"{fixtureName}.norito")));
        Assert.Equal(expectedSigned, envelope.SignedTransactionBytes);
        Assert.Equal(
            manifest.GetProperty("payload_hash").GetString(),
            Convert.ToHexString(IrohaHash.Hash(envelope.PayloadBytes)).ToLowerInvariant());
        Assert.Equal(
            manifest.GetProperty("signed_hash").GetString(),
            envelope.TransactionHashHex);

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    [Fact]
    public void SignedTransactionEnvelopeDefensivelyCopiesBytes()
    {
        var envelope = NewTransactionBuilder()
            .TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId)
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var expectedVersionedNoritoBytes = envelope.VersionedNoritoBytes;
        var expectedSignedTransactionBytes = envelope.SignedTransactionBytes;
        var expectedPayloadBytes = envelope.PayloadBytes;
        var expectedTransactionHash = envelope.TransactionHash;
        var expectedTransactionHashHex = envelope.TransactionHashHex;

        MutateFirstByte(envelope.VersionedNoritoBytes);
        MutateFirstByte(envelope.SignedTransactionBytes);
        MutateFirstByte(envelope.PayloadBytes);
        MutateFirstByte(envelope.TransactionHash);

        Assert.Equal(expectedVersionedNoritoBytes, envelope.VersionedNoritoBytes);
        Assert.Equal(expectedSignedTransactionBytes, envelope.SignedTransactionBytes);
        Assert.Equal(expectedPayloadBytes, envelope.PayloadBytes);
        Assert.Equal(expectedTransactionHash, envelope.TransactionHash);
        Assert.Equal(expectedTransactionHashHex, envelope.TransactionHashHex);
        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));

        var constructorSignatureBytes = Enumerable
            .Range(0, Ed25519Signer.SignatureLength)
            .Select(index => (byte)(0x0a + index))
            .ToArray();
        var constructorPayloadBytes = BoundPayload(0x07, 0x08, 0x09);
        var constructorSignedTransactionBytes = BuildSignedTransactionBytes(
            constructorSignatureBytes,
            constructorPayloadBytes);
        var constructorVersionedNoritoBytes = VersionSignedTransactionBytes(
            constructorSignedTransactionBytes);
        var constructorTransactionHash = ComputeTransactionHash(constructorPayloadBytes);
        var expectedConstructorVersionedNoritoBytes = constructorVersionedNoritoBytes.ToArray();
        var expectedConstructorSignedTransactionBytes = constructorSignedTransactionBytes.ToArray();
        var expectedConstructorPayloadBytes = constructorPayloadBytes.ToArray();
        var expectedConstructorTransactionHash = constructorTransactionHash.ToArray();
        var direct = new SignedTransactionEnvelope(
            constructorVersionedNoritoBytes,
            constructorSignedTransactionBytes,
            constructorPayloadBytes,
            constructorTransactionHash);

        MutateFirstByte(constructorVersionedNoritoBytes);
        MutateFirstByte(constructorSignedTransactionBytes);
        MutateFirstByte(constructorPayloadBytes);
        MutateFirstByte(constructorTransactionHash);
        MutateFirstByte(direct.VersionedNoritoBytes);
        MutateFirstByte(direct.SignedTransactionBytes);
        MutateFirstByte(direct.PayloadBytes);
        MutateFirstByte(direct.TransactionHash);

        Assert.Equal(expectedConstructorVersionedNoritoBytes, direct.VersionedNoritoBytes);
        Assert.Equal(expectedConstructorSignedTransactionBytes, direct.SignedTransactionBytes);
        Assert.Equal(expectedConstructorPayloadBytes, direct.PayloadBytes);
        Assert.Equal(expectedConstructorTransactionHash, direct.TransactionHash);
        Assert.Equal(Convert.ToHexString(expectedConstructorTransactionHash).ToLowerInvariant(), direct.TransactionHashHex);

        static void MutateFirstByte(byte[] value)
        {
            Assert.NotEmpty(value);
            value[0] ^= 0xff;
        }
    }

    [Fact]
    public void SignedTransactionUsesNestedCanonicalSignatureFieldsAndRejectsFixedOuterAlias()
    {
        var envelope = NewTransactionBuilder()
            .TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId)
            .SetCreationTimeMilliseconds(1_736_000_000_000)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        Assert.Equal(
            new byte[] { 0x8a, 0x01, 0x88, 0x01 },
            envelope.SignedTransactionBytes[..4]);
        var transactionSignature = ReadField(
            envelope.SignedTransactionBytes,
            out _);
        Assert.Equal(138, transactionSignature.Length);
        var signatureOf = ReadField(transactionSignature, out var signatureConsumed);
        Assert.Equal(transactionSignature.Length, signatureConsumed);
        Assert.Equal(136, signatureOf.Length);

        var fixedFields = new OfflineNoritoWriter();
        fixedFields.WriteField(transactionSignature);
        fixedFields.WriteField(envelope.PayloadBytes);
        fixedFields.WriteField([0]);
        var obsolete = fixedFields.ToArray();
        AssertArgumentException(
            "signedTransactionBytes",
            () => new SignedTransactionEnvelope(
                VersionSignedTransactionBytes(obsolete),
                obsolete,
                envelope.PayloadBytes,
                envelope.TransactionHash));
    }

    [Fact]
    public void TransactionIdentityExcludesAuthorizationProofBytes()
    {
        var payloadBytes = BoundPayload(0x07, 0x08, 0x09);
        var firstSignature = Enumerable.Repeat((byte)0x11, Ed25519Signer.SignatureLength).ToArray();
        var secondSignature = Enumerable.Repeat((byte)0x22, Ed25519Signer.SignatureLength).ToArray();
        var firstSigned = BuildSignedTransactionBytes(firstSignature, payloadBytes);
        var secondSigned = BuildSignedTransactionBytes(secondSignature, payloadBytes);
        var transactionHash = ComputeTransactionHash(payloadBytes);

        var first = new SignedTransactionEnvelope(
            VersionSignedTransactionBytes(firstSigned),
            firstSigned,
            payloadBytes,
            transactionHash);
        var second = new SignedTransactionEnvelope(
            VersionSignedTransactionBytes(secondSigned),
            secondSigned,
            payloadBytes,
            transactionHash);

        Assert.False(first.SignedTransactionBytes.SequenceEqual(second.SignedTransactionBytes));
        Assert.Equal(first.TransactionHash, second.TransactionHash);
    }

    [Fact]
    public void SignedTransactionEnvelopeRejectsMalformedConstructorBytes()
    {
        var signatureBytes = Enumerable.Repeat((byte)0x08, Ed25519Signer.SignatureLength).ToArray();
        var payloadBytes = BoundPayload(0x07);
        var signedTransactionBytes = BuildSignedTransactionBytes(signatureBytes, payloadBytes);
        var versionedNoritoBytes = VersionSignedTransactionBytes(signedTransactionBytes);
        var transactionHash = ComputeTransactionHash(payloadBytes);
        var malformedSignedTransactionBytes = new byte[] { 0x04, 0x05, 0x06 };

        AssertArgumentException(
            "versionedNoritoBytes",
            () => new SignedTransactionEnvelope([], signedTransactionBytes, payloadBytes, transactionHash));
        AssertArgumentException(
            "signedTransactionBytes",
            () => new SignedTransactionEnvelope([0x01], [], payloadBytes, transactionHash));
        AssertArgumentException(
            "payloadBytes",
            () => new SignedTransactionEnvelope(versionedNoritoBytes, signedTransactionBytes, [], transactionHash));
        AssertArgumentException(
            "transactionHash",
            () => new SignedTransactionEnvelope(versionedNoritoBytes, signedTransactionBytes, payloadBytes, transactionHash[..^1]));
        AssertArgumentException(
            "versionedNoritoBytes",
            () => new SignedTransactionEnvelope(
                [0x02, .. signedTransactionBytes],
                signedTransactionBytes,
                payloadBytes,
                transactionHash));
        AssertArgumentException(
            "versionedNoritoBytes",
            () => new SignedTransactionEnvelope(
                [0x01, 0xff, 0x06],
                signedTransactionBytes,
                payloadBytes,
                transactionHash));
        AssertArgumentException(
            "signedTransactionBytes",
            () => new SignedTransactionEnvelope(
                VersionSignedTransactionBytes(malformedSignedTransactionBytes),
                malformedSignedTransactionBytes,
                payloadBytes,
                ComputeTransactionHash(payloadBytes)));
        AssertArgumentException(
            "payloadBytes",
            () => new SignedTransactionEnvelope(versionedNoritoBytes, signedTransactionBytes, [0x08], transactionHash));
        AssertArgumentException(
            "signedTransactionBytes",
            () =>
            {
                var withLegacyOuterAttachment = BuildLegacySignedTransactionBytes(signatureBytes, payloadBytes);
                _ = new SignedTransactionEnvelope(
                    VersionSignedTransactionBytes(withLegacyOuterAttachment),
                    withLegacyOuterAttachment,
                    payloadBytes,
                    ComputeTransactionHash(payloadBytes));
            });
        AssertArgumentException(
            "signedTransactionBytes",
            () =>
            {
                // A witness that does not build the payload's authority (section 5.2).
                var foreign = new WireSingleKeyWitness(
                    CurveId.Ed25519,
                    Ed25519Signer.GetPublicKey(Enumerable.Repeat((byte)0x36, 32).ToArray()));
                var unbound = BuildSignedTransactionBytes(
                    signatureBytes,
                    payloadBytes,
                    witness: AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, foreign));
                _ = new SignedTransactionEnvelope(
                    VersionSignedTransactionBytes(unbound),
                    unbound,
                    payloadBytes,
                    ComputeTransactionHash(payloadBytes));
            });
        AssertArgumentException(
            "signedTransactionBytes",
            () =>
            {
                var withTrailingField = signedTransactionBytes.Concat(new byte[8]).ToArray();
                _ = new SignedTransactionEnvelope(
                    VersionSignedTransactionBytes(withTrailingField),
                    withTrailingField,
                    payloadBytes,
                    ComputeTransactionHash(payloadBytes));
            });
        AssertArgumentException(
            "transactionHash",
            () =>
            {
                var mismatchedHash = transactionHash.ToArray();
                mismatchedHash[0] ^= 0xff;
                _ = new SignedTransactionEnvelope(
                    versionedNoritoBytes,
                    signedTransactionBytes,
                    payloadBytes,
                    mismatchedHash);
            });
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E ")]
    [InlineData("soraQｹPﾁ EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("merchant@sora")]
    [InlineData("0x000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")]
    [InlineData("n753Xnﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛ")]
    public void ConstructorRejectsNonExactRequiredFields(string authorityAccountId)
    {
        Assert.Throws<ArgumentException>(() =>
            new TransactionBuilder(FixtureNetworkId, authorityAccountId, EmptyAuthorityFeePayment));
    }

    [Fact]
    public void SetCreationTimeRejectsZeroAndPreEpochValues()
    {
        var builder = NewTransactionBuilder();

        Assert.Throws<ArgumentOutOfRangeException>(() => builder.SetCreationTimeMilliseconds(0));
        Assert.Throws<ArgumentOutOfRangeException>(() => builder.SetCreationTime(DateTimeOffset.UnixEpoch));
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            builder.SetCreationTime(DateTimeOffset.UnixEpoch.AddMilliseconds(-1));
        });
    }

    [Fact]
    public void SetCreationTimeAcceptsPositiveUnixMilliseconds()
    {
        var builder = NewTransactionBuilder();

        var result = builder.SetCreationTime(DateTimeOffset.UnixEpoch.AddMilliseconds(1));

        Assert.Same(builder, result);
        Assert.Equal(1UL, builder.CreationTimeMilliseconds);
    }

    [Fact]
    public void TriggerRepetitionInstructionsRejectZeroBeforeSigning()
    {
        var builder = NewTransactionBuilder();

        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            builder.MintTriggerRepetitions(0, "settlement_window");
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            builder.BurnTriggerRepetitions(0, "settlement_window");
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            TransactionInstruction.MintTriggerRepetitions(0, "settlement_window");
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            TransactionInstruction.BurnTriggerRepetitions(0, "settlement_window");
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            _ = new MintTriggerRepetitionsInstruction(0, "settlement_window");
        });
        Assert.Throws<ArgumentOutOfRangeException>(() =>
        {
            _ = new BurnTriggerRepetitionsInstruction(0, "settlement_window");
        });

        var mint = TransactionInstruction.MintTriggerRepetitions(1, "settlement_window");
        var burn = TransactionInstruction.BurnTriggerRepetitions(1, "settlement_window");
        Assert.Throws<ArgumentOutOfRangeException>(() => mint with { Repetitions = 0 });
        Assert.Throws<ArgumentOutOfRangeException>(() => burn with { Repetitions = 0 });
        Assert.Empty(builder.Instructions);
    }

    [Theory]
    [InlineData("0.0")]
    [InlineData("0.0000")]
    [InlineData("-1")]
    [InlineData("-1.25")]
    public void AssetQuantityInstructionsRejectNoncanonicalOrNegativeValuesBeforeSigning(string quantity)
    {
        var builder = NewTransactionBuilder();

        Assert.Throws<ArgumentException>(() =>
        {
            builder.TransferAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            builder.MintAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            builder.BurnAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            TransactionInstruction.TransferAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            TransactionInstruction.MintAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            TransactionInstruction.BurnAsset(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            _ = new TransferAssetInstruction(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            _ = new MintAssetInstruction(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });
        Assert.Throws<ArgumentException>(() =>
        {
            _ = new BurnAssetInstruction(FixtureAssetDefinitionId, quantity, FixtureAccountId);
        });

        var transfer = TransactionInstruction.TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        var mint = TransactionInstruction.MintAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        var burn = TransactionInstruction.BurnAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        Assert.Throws<ArgumentException>(() => transfer with { Quantity = quantity });
        Assert.Throws<ArgumentException>(() => mint with { Quantity = quantity });
        Assert.Throws<ArgumentException>(() => burn with { Quantity = quantity });
        Assert.Empty(builder.Instructions);
    }

    [Theory]
    [InlineData("merchant@sora")]
    [InlineData("0x000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")]
    [InlineData("n753Xnﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛ")]
    public void AccountInstructionFactoriesRejectNonCanonicalAccountIdsBeforeSigning(string accountId)
    {
        var builder = NewTransactionBuilder();

        Assert.Throws<ArgumentException>(() => builder.TransferAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => builder.TransferDomain("wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => builder.TransferAssetDefinition(FixtureAssetDefinitionId, accountId));
        Assert.Throws<ArgumentException>(() => builder.TransferNft("dragon$wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => builder.MintAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => builder.BurnAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(
            () => builder.SetAssetKeyValue(FixtureAssetDefinitionId, accountId, "display_name", JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(() => builder.RemoveAssetKeyValue(FixtureAssetDefinitionId, accountId, "display_name"));
        Assert.Throws<ArgumentException>(
            () => builder.SetAccountKeyValue(accountId, "display_name", JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(() => builder.RemoveAccountKeyValue(accountId, "display_name"));

        Assert.Throws<ArgumentException>(() => TransactionInstruction.TransferAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.TransferDomain("wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.TransferAssetDefinition(FixtureAssetDefinitionId, accountId));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.TransferNft("dragon$wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.MintAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.BurnAsset(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(
            () => TransactionInstruction.SetAssetKeyValue(
                FixtureAssetDefinitionId,
                accountId,
                "display_name",
                JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(
            () => TransactionInstruction.RemoveAssetKeyValue(FixtureAssetDefinitionId, accountId, "display_name"));
        Assert.Throws<ArgumentException>(
            () => TransactionInstruction.SetAccountKeyValue(accountId, "display_name", JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(() => TransactionInstruction.RemoveAccountKeyValue(accountId, "display_name"));

        Assert.Throws<ArgumentException>(() => new TransferAssetInstruction(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => new TransferDomainInstruction("wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => new TransferAssetDefinitionInstruction(FixtureAssetDefinitionId, accountId));
        Assert.Throws<ArgumentException>(() => new TransferNftInstruction("dragon$wonderland.universal", accountId));
        Assert.Throws<ArgumentException>(() => new MintAssetInstruction(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(() => new BurnAssetInstruction(FixtureAssetDefinitionId, "1", accountId));
        Assert.Throws<ArgumentException>(
            () => new SetAssetKeyValueInstruction(
                FixtureAssetDefinitionId,
                accountId,
                "display_name",
                JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(
            () => new RemoveAssetKeyValueInstruction(FixtureAssetDefinitionId, accountId, "display_name"));
        Assert.Throws<ArgumentException>(
            () => new SetAccountKeyValueInstruction(accountId, "display_name", JsonValue.Create("Treasury buffer")));
        Assert.Throws<ArgumentException>(() => new RemoveAccountKeyValueInstruction(accountId, "display_name"));

        var transferAsset = TransactionInstruction.TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        var transferDomain = TransactionInstruction.TransferDomain("wonderland.universal", FixtureAccountId);
        var transferDefinition = TransactionInstruction.TransferAssetDefinition(FixtureAssetDefinitionId, FixtureAccountId);
        var transferNft = TransactionInstruction.TransferNft("dragon$wonderland.universal", FixtureAccountId);
        var mint = TransactionInstruction.MintAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        var burn = TransactionInstruction.BurnAsset(FixtureAssetDefinitionId, "1", FixtureAccountId);
        var setAsset = TransactionInstruction.SetAssetKeyValue(
            FixtureAssetDefinitionId,
            FixtureAccountId,
            "display_name",
            JsonValue.Create("Treasury buffer"));
        var removeAsset = TransactionInstruction.RemoveAssetKeyValue(
            FixtureAssetDefinitionId,
            FixtureAccountId,
            "display_name");
        var setAccount = TransactionInstruction.SetAccountKeyValue(
            FixtureAccountId,
            "display_name",
            JsonValue.Create("Treasury buffer"));
        var removeAccount = TransactionInstruction.RemoveAccountKeyValue(FixtureAccountId, "display_name");

        Assert.Throws<ArgumentException>(() => transferAsset with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => transferDomain with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => transferDefinition with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => transferNft with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => mint with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => burn with { DestinationAccountId = accountId });
        Assert.Throws<ArgumentException>(() => setAsset with { AccountId = accountId });
        Assert.Throws<ArgumentException>(() => removeAsset with { AccountId = accountId });
        Assert.Throws<ArgumentException>(() => setAccount with { AccountId = accountId });
        Assert.Throws<ArgumentException>(() => removeAccount with { AccountId = accountId });
        Assert.Empty(builder.Instructions);
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" memo")]
    [InlineData("memo ")]
    [InlineData("\u00A0memo")]
    [InlineData("memo\u00A0")]
    [InlineData("me mo")]
    [InlineData("me\u00A0mo")]
    [InlineData("me\u0000mo")]
    public void SetMetadataRejectsNonExactKeys(string key)
    {
        var builder = NewTransactionBuilder();

        Assert.Throws<ArgumentException>(() =>
        {
            builder.SetMetadata(key, JsonValue.Create("value"));
        });
        Assert.Empty(builder.Metadata);
    }

    [Theory]
    [InlineData("")]
    [InlineData(" memo")]
    [InlineData("memo ")]
    [InlineData("me mo")]
    [InlineData("me\u001Fmo")]
    public void ReplaceMetadataRejectsNonExactKeysWithoutMutatingExistingMetadata(string key)
    {
        var builder = NewTransactionBuilder().SetMetadata("existing", JsonValue.Create("keep"));
        var replacement = new Dictionary<string, JsonNode?>
        {
            ["next"] = JsonValue.Create("value"),
            [key] = JsonValue.Create("bad"),
        };

        Assert.Throws<ArgumentException>(() =>
        {
            builder.ReplaceMetadata(replacement);
        });
        var existing = Assert.Single(builder.Metadata);
        Assert.Equal("existing", existing.Key);
        Assert.Equal("\"keep\"", existing.Value!.ToJsonString());
    }

    [Theory]
    [InlineData("")]
    [InlineData("00000042")]
    [InlineData("hash:32c903e5b3497e34c2b844ebfe8a39c19e6cf8f95d44c1ffb8ba9dcb42f91149#a2f0")]
    [InlineData("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#0000")]
    [InlineData("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91148#B2D1")]
    [InlineData("genesis")]
    public void NetworkIdRejectsNonCanonicalTransactionDomains(string networkId)
    {
        Assert.Throws<FormatException>(() => NetworkId.Parse(networkId));
    }

    [Fact]
    public void TransactionEncodingContextEncodesExactNetworkDomain()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);
        var encoded = context.EncodeNetworkDomain(FixtureNetworkId);
        var expected = new byte[sizeof(uint) + 1 + NetworkId.ByteLength];
        expected[sizeof(uint)] = NetworkId.ByteLength;
        FixtureNetworkId.ToBytes().CopyTo(expected, sizeof(uint) + 1);

        Assert.Equal(expected, encoded);
        AssertNetworkDomain(encoded);
    }

    [Fact]
    public void TransactionEncodingContextEncodesTheFixtureAccountIdBytes()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        // The u64 count 50, then the commitment of the fixture key (section 2.3).
        var id = AccountIdCommitment.SingleKeyId(
            CurveId.Ed25519,
            Ed25519Signer.GetPublicKey(Convert.FromHexString(FixtureSeedHex)));
        Assert.Equal(
            Convert.FromHexString("3200000000000000" + Convert.ToHexString(id)),
            context.EncodeAccountId(FixtureAccountId));
    }

    [Fact]
    public void TransactionBuilderAcceptsCanonicalEmbeddedI105DiscriminantAndVerifiesKeyBytes()
    {
        const ushort embeddedDiscriminant = 369;
        var privateKeySeed = Convert.FromHexString(FixtureSeedHex);
        var publicKey = Ed25519Signer.GetPublicKey(privateKeySeed);
        var authority = AccountAddress.FromPublicKey(publicKey)
            .ToI105(embeddedDiscriminant);
        var context = new TransactionEncodingContext(authority);

        Assert.NotEqual(FixtureAccountId, authority);
        Assert.Equal(
            authority,
            AccountAddress.Parse(authority, embeddedDiscriminant).ToI105(embeddedDiscriminant));
        Assert.Equal(
            new TransactionEncodingContext(FixtureAccountId).EncodeAccountId(FixtureAccountId),
            context.EncodeAccountId(authority));
        context.EnsureAuthorityMatchesPrivateKey(privateKeySeed);

        var envelope = new TransactionBuilder(FixtureNetworkId, authority, EmptyAuthorityFeePayment)
            .TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId)
            .SetCreationTimeMilliseconds(1_736_000_000_000)
            .BuildSigned(privateKeySeed);

        AssertSignedEnvelopeStructure(envelope, privateKeySeed);
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(" alice")]
    [InlineData("alice ")]
    [InlineData("\u00A0alice")]
    [InlineData("ali ce")]
    [InlineData("ali\u00A0ce")]
    [InlineData("ali\u0000ce")]
    [InlineData("a@b")]
    [InlineData("a#b")]
    [InlineData("a$b")]
    [InlineData("cafe\u0301")]
    [InlineData("a\u2066b")]
    public void TransactionEncodingContextRejectsNonExactNames(string name)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Throws<ArgumentException>(() => context.EncodeName(name));
    }

    [Theory]
    [InlineData("caf\u00e9")]
    [InlineData("\u56f3\u66f8\u9928")]
    [InlineData("name-\U0001f4de")]
    public void CanonicalUnicodeNamesRetainExactTransactionBytes(string name)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);
        Assert.Equal(name, ReadNoritoString(context.EncodeName(name)));
        var envelope = NewTransactionBuilder()
            .TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId)
            .SetMetadata(name, JsonValue.Create("exact"))
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));
        Assert.Equal(name, Assert.Single(ReadEncodedMetadata(envelope.PayloadBytes)).Key);
        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    [Fact]
    public void NameEncodingRejectsUnpairedSurrogatesAndCountsUtf8Bytes()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);
        foreach (var boundary in new[] { new string('a', 255), new string('\u00e9', 127) + "a" })
            Assert.Equal(boundary, ReadNoritoString(context.EncodeName(boundary)));
        foreach (var invalid in new[] { new string('a', 256), new string('\u00e9', 128), new string('\ud800', 1), new string('\udc00', 1) })
            Assert.Throws<ArgumentException>(() => context.EncodeName(invalid));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" 1")]
    [InlineData("1 ")]
    [InlineData("\u00A01")]
    [InlineData("+1")]
    [InlineData("+0.1")]
    [InlineData("-0")]
    [InlineData("-0.0")]
    [InlineData("01")]
    [InlineData("01.0")]
    [InlineData(".1")]
    [InlineData("1.")]
    [InlineData("-")]
    [InlineData("1 0")]
    [InlineData("1.\u00A00")]
    [InlineData("1\u0000")]
    public void CanonicalQuantityParserRejectsNonExactNumerics(string numeric)
    {
        Assert.Throws<NumericV1.NumericException>(() => NumericV1.QuantityValue.ParseCanonical(numeric));
    }

    [Theory]
    [InlineData("0")]
    [InlineData("1")]
    [InlineData("1.23")]
    [InlineData("0.0000000000000000000000000001")]
    public void TransactionEncodingContextAcceptsCanonicalQuantities(string numeric)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.NotEmpty(context.EncodeQuantity(NumericV1.QuantityValue.ParseCanonical(numeric)));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" dragon$wonderland.universal")]
    [InlineData("dragon$wonderland.universal ")]
    [InlineData("dragon$ wonderland")]
    [InlineData("dra gon$wonderland.universal")]
    [InlineData("dra\u0000gon$wonderland.universal")]
    public void TransactionEncodingContextRejectsNonExactNftIds(string nftId)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Throws<ArgumentException>(() => context.EncodeNftId(nftId));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" 62Fk4FPcMuLvW5QjDGNF2a4jAmjM")]
    [InlineData("62Fk4FPcMuLvW5QjDGNF2a4jAmjM ")]
    [InlineData("62Fk4FPcMuLvW5QjDGNF2 a4jAmjM")]
    [InlineData("62Fk4FPcMuLvW5QjDGNF2a4jAmjM\u0000")]
    public void TransactionEncodingContextRejectsNonExactAssetDefinitionIds(string assetDefinitionId)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Throws<ArgumentException>(() => context.EncodeAssetDefinitionId(assetDefinitionId));
    }

    [Fact]
    public void TransactionEncodingContextRejectsNonExactHashAndFixedByteLiterals()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);
        var hash = new string('a', 64);

        foreach (var literal in new[] { "", " ", " " + hash, hash + " ", "\u00A0" + hash, hash[..32] + " " + hash[32..], hash + "\u0000" })
        {
            Assert.ThrowsAny<ArgumentException>(() => context.EncodeHashLiteral(literal));
        }

        foreach (var literal in new[] { "", " ", " 0x0102", "0x0102 ", "\u00A00x0102", "0x01 02", "0x0102\u0000" })
        {
            Assert.ThrowsAny<ArgumentException>(() => context.EncodeFixedBytesLiteral(literal, expectedLength: 2));
        }
    }

    [Theory]
    [InlineData("0x010203", 2)]
    [InlineData("0x010", 2)]
    [InlineData("0xzz", 1)]
    [InlineData("zz", 1)]
    public void TransactionEncodingContextRejectsMalformedFixedByteLiterals(
        string literal,
        int expectedLength)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Throws<ArgumentException>(() => context.EncodeFixedBytesLiteral(literal, expectedLength));
    }

    [Fact]
    public void TransactionEncodingContextEncodesNullOptionalStringAsNone()
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Equal(new byte[] { 0 }, context.EncodeOptionalString(null));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" sort_key")]
    [InlineData("sort_key ")]
    [InlineData("sort key")]
    [InlineData("sort\u00A0key")]
    [InlineData("sort\u0000key")]
    public void TransactionEncodingContextRejectsNonExactOptionalStrings(string value)
    {
        var context = new TransactionEncodingContext(FixtureAccountId);

        Assert.Throws<ArgumentException>(() => context.EncodeOptionalString(value));
    }

    [Theory]
    [InlineData(" soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E ")]
    [InlineData("soraQｹPﾁ EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")]
    [InlineData("merchant@sora")]
    [InlineData("0x000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")]
    [InlineData("n753Xnﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛﾛ")]
    public void TransactionEncodingContextRejectsNonExactAccountIds(string accountId)
    {
        Assert.Throws<ArgumentException>(() => new TransactionEncodingContext(accountId));

        var context = new TransactionEncodingContext(FixtureAccountId);
        Assert.Throws<ArgumentException>(() => context.EncodeAccountId(accountId));
    }

    [Theory]
    [MemberData(nameof(NonExactInstructionFieldCases))]
    public void BuildSignedRejectsNonExactInstructionFields(
        string label,
        Action<TransactionBuilder> configure)
    {
        var builder = NewTransactionBuilder()
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17);
        var configureException = Record.Exception(() => configure(builder));
        if (configureException is not null)
        {
            var argumentException = Assert.IsAssignableFrom<ArgumentException>(configureException);
            Assert.NotEmpty(label);
            Assert.NotEmpty(argumentException.Message);
            return;
        }

        var exception = Assert.ThrowsAny<ArgumentException>(() =>
        {
            builder.BuildSigned(Convert.FromHexString(FixtureSeedHex));
        });
        Assert.NotEmpty(label);
        Assert.NotEmpty(exception.Message);
    }

    [Fact]
    public void EncodeInstructionBoxRejectsNonExactAuthority()
    {
        var instruction = TransactionInstruction.TransferDomain("wonderland.universal", FixtureAccountId);

        Assert.Throws<ArgumentException>(() => instruction.EncodeInstructionBox(" " + FixtureAccountId));
        Assert.Throws<ArgumentException>(() => instruction.EncodeInstructionBox(FixtureAccountId + " "));
        Assert.Throws<ArgumentException>(() => instruction.EncodeInstructionBox(FixtureAccountId.Insert(8, " ")));
        Assert.Throws<ArgumentException>(() => instruction.EncodeInstructionBox("soraQｹPﾁ\u0000EﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"));
    }

    [Theory]
    [InlineData(0, 1)]
    [InlineData(30, 0)]
    [InlineData(0.0001, 1)]
    [InlineData(30, 0.0001)]
    [InlineData(5000000, 1)]
    [InlineData(30, 5000000)]
    public async Task LedgerClientRejectsUnusableWaitOptionsBeforeQuoteOrSubmission(double timeout, double interval)
    {
        var seed = Convert.FromHexString(FixtureSeedHex);
        var builder = new TransactionBuilder(FixtureNetworkId, FixtureAccountId, EmptyAuthorityFeePayment)
            .TransferAsset("62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "15.75", FixtureAccountId)
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17);
        var signed = builder.BuildSigned(seed);
        var calls = new List<string>();
        using var handler = new RecordingHandler(request =>
        {
            var path = request.RequestUri!.AbsolutePath;
            calls.Add(path);
            return path == "/v1/node/capabilities"
                ? new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(
                        ToriiClientTests.TransactionSubmissionCapabilitiesJson(), Encoding.UTF8, "application/json"),
                }
                : new HttpResponseMessage(HttpStatusCode.Accepted);
        });
        using var client = new IrohaClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                NetworkId = FixtureNetworkId,
                CanonicalRequestCredentials = new CanonicalRequestCredentials(FixtureAccountId, seed),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);
        var options = new PipelineSubmitOptions
        {
            Timeout = TimeSpan.FromSeconds(timeout),
            PollInterval = TimeSpan.FromSeconds(interval),
        };
        var token = TestContext.Current.CancellationToken;
        await Assert.ThrowsAsync<ArgumentOutOfRangeException>(() =>
            client.Ledger.SubmitAndWaitAsync(signed, options, token));
        Assert.Empty(calls);
        await Assert.ThrowsAsync<ArgumentOutOfRangeException>(() =>
            client.Ledger.QuoteSignAndSubmitAsync(builder, seed, options, token));
        Assert.Empty(calls);
    }

    [Fact]
    public async Task LedgerClientSubmitAndWaitPollsUntilAuthoritativeFinality()
    {
        var transaction = new TransactionBuilder(
            FixtureNetworkId,
            "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
            EmptyAuthorityFeePayment)
            .TransferAsset("62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "15.75", "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E")
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var statusPollCount = 0;
        var transactionHashHex = transaction.TransactionHashHex;
        using var handler = new RecordingHandler(request =>
        {
            if (request.RequestUri!.AbsolutePath == "/v1/node/capabilities")
            {
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(
                        ToriiClientTests.TransactionSubmissionCapabilitiesJson(),
                        Encoding.UTF8,
                        "application/json"),
                };
            }

            if (request.RequestUri!.AbsolutePath == "/v1/pipeline/transactions")
            {
                var admission = new HttpResponseMessage(HttpStatusCode.Accepted);
                admission.Headers.Add("x-iroha-entrypoint-hash", transactionHashHex);
                admission.Headers.Add("x-iroha-signed-transaction-hash", transactionHashHex);
                return admission;
            }

            statusPollCount++;
            Assert.Contains("scope=global", request.RequestUri.Query, StringComparison.Ordinal);
            Assert.Equal("application/json", Assert.Single(request.Headers.Accept).MediaType);
            var body = statusPollCount switch
            {
                1 => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Queued" },
                      "scope": "global",
                      "resolved_from": "queue"
                    }
                    """,
                2 => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Committed" },
                      "scope": "global",
                      "resolved_from": "cache"
                    }
                    """,
                3 => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Applied", "block_height": 10 },
                      "scope": "global",
                      "resolved_from": "cache"
                    }
                    """,
                4 => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Rejected" },
                      "scope": "global",
                      "resolved_from": "cache"
                    }
                    """,
                5 => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Expired" },
                      "scope": "global",
                      "resolved_from": "queue"
                    }
                    """,
                _ => $$"""
                    {
                      "hash": "{{transactionHashHex}}",
                      "status": { "kind": "Applied", "block_height": 11 },
                      "scope": "global",
                      "resolved_from": "state"
                    }
                    """,
            };

            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent(body, Encoding.UTF8, "application/json"),
            };
        });

        using var client = new IrohaClient(
            new Uri("https://torii.example"),
            new HttpClient(handler),
            new ToriiClientOptions
            {
                NetworkId = FixtureNetworkId,
                CanonicalRequestCredentials = new CanonicalRequestCredentials(
                    FixtureAccountId,
                    Convert.FromHexString(FixtureSeedHex)),
            },
            TransactionSubmissionTransportAssurance.OneShotWithoutRedirectsOrRetries);
        // The wait runs on a virtual clock: its deadline and poll delays do not depend on
        // wall-clock load, and exactly five poll intervals pass between the six polls.
        var clock = new SteppedTimeProvider(autoAdvanceLimit: TimeSpan.FromMilliseconds(1));
        var status = await client.Ledger.SubmitAndWaitAsync(
            transaction,
            new PipelineSubmitOptions
            {
                PollInterval = TimeSpan.FromMilliseconds(1),
                Timeout = TimeSpan.FromSeconds(1),
                TimeProvider = clock,
            }, cancellationToken: TestContext.Current.CancellationToken);

        Assert.Equal(PipelineTransactionState.Applied, status.State);
        Assert.Equal((ulong)11, status.BlockHeight);
        Assert.True(status.IsTerminal);
        Assert.True(status.IsSuccess);
        Assert.Equal(6, statusPollCount);
        Assert.Equal(TimeSpan.FromMilliseconds(5), clock.Elapsed);
    }

    /// <summary>
    /// A virtual clock for one-shot timers. A timer due within <c>autoAdvanceLimit</c> fires at
    /// once and moves the clock to its due time; a longer timer fires only when the clock reaches
    /// it. Wall-clock time never moves it.
    /// </summary>
    private sealed class SteppedTimeProvider(TimeSpan autoAdvanceLimit) : TimeProvider
    {
        private readonly object gate = new();
        private readonly List<SteppedTimer> pending = [];
        private long nowTicks;

        public TimeSpan Elapsed
        {
            get
            {
                lock (gate)
                {
                    return TimeSpan.FromTicks(nowTicks);
                }
            }
        }

        public override long TimestampFrequency => TimeSpan.TicksPerSecond;

        public override long GetTimestamp() => Elapsed.Ticks;

        // Simulate a busy runtime with the expiry callback still waiting for a thread.
        public void AdvanceBeforeTimerDispatch(TimeSpan elapsed)
        {
            lock (gate)
            {
                nowTicks += elapsed.Ticks;
            }
        }

        public override DateTimeOffset GetUtcNow() => DateTimeOffset.UnixEpoch + Elapsed;

        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            Assert.Equal(Timeout.InfiniteTimeSpan, period);
            var timer = new SteppedTimer(this, callback, state);
            Schedule(timer, dueTime);
            return timer;
        }

        private void Schedule(SteppedTimer timer, TimeSpan dueTime)
        {
            List<SteppedTimer> due;
            lock (gate)
            {
                pending.Remove(timer);
                if (dueTime == Timeout.InfiniteTimeSpan)
                {
                    return;
                }

                timer.DueTicks = nowTicks + dueTime.Ticks;
                pending.Add(timer);
                if (dueTime <= autoAdvanceLimit)
                {
                    nowTicks = Math.Max(nowTicks, timer.DueTicks);
                }

                due = pending.Where(candidate => candidate.DueTicks <= nowTicks).ToList();
                pending.RemoveAll(due.Contains);
            }

            foreach (var fired in due)
            {
                ThreadPool.QueueUserWorkItem(_ => fired.Fire());
            }
        }

        private void Cancel(SteppedTimer timer)
        {
            lock (gate)
            {
                pending.Remove(timer);
            }
        }

        private sealed class SteppedTimer(SteppedTimeProvider owner, TimerCallback callback, object? state) : ITimer
        {
            public long DueTicks { get; set; }

            public void Fire() => callback(state);

            public bool Change(TimeSpan dueTime, TimeSpan period)
            {
                Assert.Equal(Timeout.InfiniteTimeSpan, period);
                owner.Schedule(this, dueTime);
                return true;
            }

            public void Dispose() => owner.Cancel(this);

            public ValueTask DisposeAsync()
            {
                Dispose();
                return ValueTask.CompletedTask;
            }
        }
    }

    [Fact]
    public void PipelineSubmitOptionsDoesNotExposeFinalityPolicy()
    {
        var properties = typeof(PipelineSubmitOptions)
            .GetProperties(System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Instance)
            .Select(static property => property.Name)
            .ToArray();

        Assert.DoesNotContain("Scope", properties);
        Assert.DoesNotContain("SuccessStates", properties);
        Assert.DoesNotContain("FailureStates", properties);
        Assert.Equal(["PollInterval", "Timeout"], properties.Order(StringComparer.Ordinal));
    }

    [Fact]
    public async Task LedgerClientWaitFailsOnlyOnAuthoritativeRejectedOrExpired()
    {
        const string transactionHash = "da01f3a369d10e6ad78f241c86f4fe2d5481ff13ace97e6fb5db5c30240bdb3b";
        foreach (var kind in new[] { "Rejected", "Expired" })
        {
            using var handler = new RecordingHandler(request =>
            {
                Assert.Contains("scope=global", request.RequestUri!.Query, StringComparison.Ordinal);
                Assert.Equal("application/json", Assert.Single(request.Headers.Accept).MediaType);
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent($$"""
                        {
                          "hash": "{{transactionHash}}",
                          "status": { "kind": "{{kind}}" },
                          "scope": "global",
                          "resolved_from": "state"
                        }
                        """, Encoding.UTF8, "application/json"),
                };
            });
            using var client = new IrohaClient(
                new Uri("https://torii.example"),
                new HttpClient(handler));

            var error = await Assert.ThrowsAsync<InvalidOperationException>(() =>
                client.Ledger.WaitForAsync(
                    transactionHash,
                    new PipelineSubmitOptions
                    {
                        PollInterval = TimeSpan.FromMilliseconds(1),
                        Timeout = TimeSpan.FromSeconds(1),
                    },
                    TestContext.Current.CancellationToken));

            Assert.Contains(kind, error.Message, StringComparison.Ordinal);
        }
    }

    [Theory]
    [InlineData("Applied")]
    [InlineData("Rejected")]
    [InlineData("error")]
    public async Task LedgerClientWaitChecksElapsedTimeBeforeAcceptingLateReads(string kind)
    {
        var hash = new string('1', 64);
        var clock = new SteppedTimeProvider(TimeSpan.Zero);
        var options = new PipelineSubmitOptions { TimeProvider = clock, Timeout = TimeSpan.FromSeconds(1) };
        using var handler = new RecordingHandler(_ =>
        {
            clock.AdvanceBeforeTimerDispatch(options.Timeout);
            if (kind == "error")
            {
                throw new HttpRequestException("Late transport error");
            }
            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent($$"""
                    {
                      "hash": "{{hash}}", "status": {"kind": "{{kind}}", "block_height": 9},
                      "scope": "global", "resolved_from": "state"
                    }
                    """, Encoding.UTF8, "application/json"),
            };
        });
        using var client = new IrohaClient(new Uri("https://torii.example"), new HttpClient(handler));
        var error = await Assert.ThrowsAsync<TimeoutException>(() =>
            client.Ledger.WaitForAsync(hash, options, TestContext.Current.CancellationToken));
        Assert.Contains(hash, error.Message, StringComparison.Ordinal);
        if (kind == "error")
        {
            Assert.IsType<HttpRequestException>(error.InnerException);
        }
    }

    [Fact]
    public async Task LedgerClientWaitReportsTimeoutSeparatelyFromCallerCancellation()
    {
        const string transactionHash =
            "da01f3a369d10e6ad78f241c86f4fe2d5481ff13ace97e6fb5db5c30240bdb3b";
        using var handler = new RecordingHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new StringContent($$"""
                {
                  "hash": "{{transactionHash}}",
                  "status": { "kind": "Queued" },
                  "scope": "global",
                  "resolved_from": "queue"
                }
                """, Encoding.UTF8, "application/json"),
        });
        using var client = new IrohaClient(
            new Uri("https://torii.example"),
            new HttpClient(handler));

        var error = await Assert.ThrowsAsync<TimeoutException>(() =>
            client.Ledger.WaitForAsync(
                transactionHash,
                new PipelineSubmitOptions
                {
                    PollInterval = TimeSpan.FromMilliseconds(10),
                    Timeout = TimeSpan.FromMilliseconds(1),
                },
                TestContext.Current.CancellationToken));

        Assert.Contains(transactionHash, error.Message, StringComparison.Ordinal);
        Assert.Contains("00:00:00.0010000", error.Message, StringComparison.Ordinal);
    }

    [Fact]
    public void BuildSignedEncodesAssetMetadataInstructions()
    {
        var envelope = new TransactionBuilder(
                FixtureNetworkId,
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                EmptyAuthorityFeePayment)
            .SetAssetKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "display_name",
                JsonValue.Create("Treasury buffer"))
            .RemoveAssetKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "legacy_flag")
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        Assert.Equal(2, instructions.Count);

        Assert.Equal("iroha.instruction.v1::transparent::SetAssetKeyValue", instructions[0].WireId);
        var setPayload = SkipNoritoHeader(instructions[0].Payload);
        _ = ReadField(setPayload, out var setOffsetAfterAsset);
        var setKey = ReadNoritoString(ReadField(setPayload[setOffsetAfterAsset..], out var setOffsetAfterKey));
        var setValue = ReadWrappedString(ReadField(setPayload[(setOffsetAfterAsset + setOffsetAfterKey)..], out _));
        Assert.Equal("display_name", setKey);
        Assert.Equal("\"Treasury buffer\"", setValue);

        Assert.Equal("iroha.instruction.v1::transparent::RemoveAssetKeyValue", instructions[1].WireId);
        var removePayload = SkipNoritoHeader(instructions[1].Payload);
        _ = ReadField(removePayload, out var removeOffsetAfterAsset);
        var removeKey = ReadNoritoString(ReadField(removePayload[removeOffsetAfterAsset..], out _));
        Assert.Equal("legacy_flag", removeKey);

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    [Fact]
    public void AddInstructionAcceptsAccountAndAssetDefinitionMetadataFactories()
    {
        var builder = new TransactionBuilder(
            FixtureNetworkId,
            "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
            EmptyAuthorityFeePayment)
            .AddInstruction(TransactionInstruction.SetDomainKeyValue(
                "wonderland.universal",
                "display_name",
                JsonValue.Create("Treasury buffer")))
            .AddInstruction(TransactionInstruction.RemoveDomainKeyValue(
                "wonderland.universal",
                "legacy_flag"))
            .AddInstruction(TransactionInstruction.SetAccountKeyValue(
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "display_name",
                JsonValue.Create("Treasury buffer")))
            .AddInstruction(TransactionInstruction.RemoveAccountKeyValue(
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "legacy_flag"))
            .AddInstruction(TransactionInstruction.SetAssetDefinitionKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "ticker",
                JsonValue.Create("XOR")))
            .AddInstruction(TransactionInstruction.RemoveAssetDefinitionKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "deprecated_label"));

        Assert.Collection(
            builder.Instructions,
            instruction => Assert.IsType<SetDomainKeyValueInstruction>(instruction),
            instruction => Assert.IsType<RemoveDomainKeyValueInstruction>(instruction),
            instruction => Assert.IsType<SetAccountKeyValueInstruction>(instruction),
            instruction => Assert.IsType<RemoveAccountKeyValueInstruction>(instruction),
            instruction => Assert.IsType<SetAssetDefinitionKeyValueInstruction>(instruction),
            instruction => Assert.IsType<RemoveAssetDefinitionKeyValueInstruction>(instruction));
    }

    [Fact]
    public void BuildSignedEncodesAccountAndAssetDefinitionMetadataInstructions()
    {
        var envelope = new TransactionBuilder(
                FixtureNetworkId,
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                EmptyAuthorityFeePayment)
            .SetDomainKeyValue(
                "wonderland.universal",
                "display_name",
                JsonValue.Create("Treasury buffer"))
            .RemoveDomainKeyValue(
                "wonderland.universal",
                "legacy_flag")
            .SetAccountKeyValue(
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "display_name",
                JsonValue.Create("Treasury buffer"))
            .RemoveAccountKeyValue(
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                "legacy_flag")
            .SetAssetDefinitionKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "ticker",
                JsonValue.Create("XOR"))
            .RemoveAssetDefinitionKeyValue(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "deprecated_label")
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        Assert.Equal(6, instructions.Count);

        Assert.Equal("iroha.set_key_value", instructions[0].WireId);
        var setDomainPayload = SkipNoritoHeader(instructions[0].Payload);
        Assert.Equal(0u, BinaryPrimitives.ReadUInt32LittleEndian(setDomainPayload[..4]));
        var setDomain = ReadField(setDomainPayload[4..], out var setDomainFieldLength);
        Assert.Equal(setDomainPayload.Length - 4, setDomainFieldLength);
        var setDomainId = ReadField(setDomain, out var setDomainOffsetAfterObject);
        Assert.Equal("wonderland.universal", ReadDomainId(setDomainId));
        var setDomainKey = ReadNoritoString(ReadField(setDomain[setDomainOffsetAfterObject..], out var setDomainOffsetAfterKey));
        var setDomainValue = ReadWrappedString(ReadField(setDomain[(setDomainOffsetAfterObject + setDomainOffsetAfterKey)..], out _));
        Assert.Equal("display_name", setDomainKey);
        Assert.Equal("\"Treasury buffer\"", setDomainValue);

        Assert.Equal("iroha.remove_key_value", instructions[1].WireId);
        var removeDomainPayload = SkipNoritoHeader(instructions[1].Payload);
        Assert.Equal(0u, BinaryPrimitives.ReadUInt32LittleEndian(removeDomainPayload[..4]));
        var removeDomain = ReadField(removeDomainPayload[4..], out var removeDomainFieldLength);
        Assert.Equal(removeDomainPayload.Length - 4, removeDomainFieldLength);
        var removeDomainId = ReadField(removeDomain, out var removeDomainOffsetAfterObject);
        Assert.Equal("wonderland.universal", ReadDomainId(removeDomainId));
        var removeDomainKey = ReadNoritoString(ReadField(removeDomain[removeDomainOffsetAfterObject..], out _));
        Assert.Equal("legacy_flag", removeDomainKey);

        Assert.Equal("iroha.set_key_value", instructions[2].WireId);
        var setAccountPayload = SkipNoritoHeader(instructions[2].Payload);
        Assert.Equal(1u, BinaryPrimitives.ReadUInt32LittleEndian(setAccountPayload[..4]));
        var setAccountFields = ReadVariantFields(setAccountPayload);
        _ = ReadField(setAccountFields, out var setAccountOffsetAfterObject);
        var setAccountKey = ReadNoritoString(ReadField(setAccountFields[(setAccountOffsetAfterObject)..], out var setAccountOffsetAfterKey));
        var setAccountValue = ReadWrappedString(ReadField(setAccountFields[(setAccountOffsetAfterObject + setAccountOffsetAfterKey)..], out _));
        Assert.Equal("display_name", setAccountKey);
        Assert.Equal("\"Treasury buffer\"", setAccountValue);

        Assert.Equal("iroha.remove_key_value", instructions[3].WireId);
        var removeAccountPayload = SkipNoritoHeader(instructions[3].Payload);
        Assert.Equal(1u, BinaryPrimitives.ReadUInt32LittleEndian(removeAccountPayload[..4]));
        var removeAccountFields = ReadVariantFields(removeAccountPayload);
        _ = ReadField(removeAccountFields, out var removeAccountOffsetAfterObject);
        var removeAccountKey = ReadNoritoString(ReadField(removeAccountFields[(removeAccountOffsetAfterObject)..], out _));
        Assert.Equal("legacy_flag", removeAccountKey);

        Assert.Equal("iroha.set_key_value", instructions[4].WireId);
        var setAssetDefinitionPayload = SkipNoritoHeader(instructions[4].Payload);
        Assert.Equal(2u, BinaryPrimitives.ReadUInt32LittleEndian(setAssetDefinitionPayload[..4]));
        var setAssetDefinitionFields = ReadVariantFields(setAssetDefinitionPayload);
        _ = ReadField(setAssetDefinitionFields, out var setAssetDefinitionOffsetAfterObject);
        var setAssetDefinitionKey = ReadNoritoString(ReadField(setAssetDefinitionFields[(setAssetDefinitionOffsetAfterObject)..], out var setAssetDefinitionOffsetAfterKey));
        var setAssetDefinitionValue = ReadWrappedString(ReadField(setAssetDefinitionFields[(setAssetDefinitionOffsetAfterObject + setAssetDefinitionOffsetAfterKey)..], out _));
        Assert.Equal("ticker", setAssetDefinitionKey);
        Assert.Equal("\"XOR\"", setAssetDefinitionValue);

        Assert.Equal("iroha.remove_key_value", instructions[5].WireId);
        var removeAssetDefinitionPayload = SkipNoritoHeader(instructions[5].Payload);
        Assert.Equal(2u, BinaryPrimitives.ReadUInt32LittleEndian(removeAssetDefinitionPayload[..4]));
        var removeAssetDefinitionFields = ReadVariantFields(removeAssetDefinitionPayload);
        _ = ReadField(removeAssetDefinitionFields, out var removeAssetDefinitionOffsetAfterObject);
        var removeAssetDefinitionKey = ReadNoritoString(ReadField(removeAssetDefinitionFields[(removeAssetDefinitionOffsetAfterObject)..], out _));
        Assert.Equal("deprecated_label", removeAssetDefinitionKey);

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    [Fact]
    public void AddInstructionAcceptsNftAndTriggerFactories()
    {
        var builder = new TransactionBuilder(
            FixtureNetworkId,
            "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
            EmptyAuthorityFeePayment)
            .AddInstruction(TransactionInstruction.SetNftKeyValue(
                "dragon$wonderland.universal",
                "rarity",
                JsonValue.Create("legendary")))
            .AddInstruction(TransactionInstruction.RemoveNftKeyValue(
                "dragon$wonderland.universal",
                "legacy_flag"))
            .AddInstruction(TransactionInstruction.SetTriggerKeyValue(
                "settlement_window",
                "mode",
                JsonValue.Create("strict")))
            .AddInstruction(TransactionInstruction.RemoveTriggerKeyValue(
                "settlement_window",
                "legacy_flag"))
            .AddInstruction(TransactionInstruction.MintTriggerRepetitions(3, "settlement_window"))
            .AddInstruction(TransactionInstruction.BurnTriggerRepetitions(1, "settlement_window"))
            .AddInstruction(TransactionInstruction.ExecuteTrigger(
                "settlement_window",
                JsonNode.Parse("""{ "force": true }""")));

        Assert.Collection(
            builder.Instructions,
            instruction => Assert.IsType<SetNftKeyValueInstruction>(instruction),
            instruction => Assert.IsType<RemoveNftKeyValueInstruction>(instruction),
            instruction => Assert.IsType<SetTriggerKeyValueInstruction>(instruction),
            instruction => Assert.IsType<RemoveTriggerKeyValueInstruction>(instruction),
            instruction => Assert.IsType<MintTriggerRepetitionsInstruction>(instruction),
            instruction => Assert.IsType<BurnTriggerRepetitionsInstruction>(instruction),
            instruction => Assert.IsType<ExecuteTriggerInstruction>(instruction));
    }

    [Fact]
    public void BuildSignedEncodesNftAndTriggerInstructions()
    {
        var envelope = new TransactionBuilder(
                FixtureNetworkId,
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
                EmptyAuthorityFeePayment)
            .SetNftKeyValue(
                "dragon$wonderland.universal",
                "rarity",
                JsonValue.Create("legendary"))
            .RemoveNftKeyValue(
                "dragon$wonderland.universal",
                "legacy_flag")
            .SetTriggerKeyValue(
                "settlement_window",
                "mode",
                JsonValue.Create("strict"))
            .RemoveTriggerKeyValue(
                "settlement_window",
                "legacy_flag")
            .MintTriggerRepetitions(3, "settlement_window")
            .BurnTriggerRepetitions(1, "settlement_window")
            .ExecuteTrigger(
                "settlement_window",
                JsonNode.Parse("""{ "force": true }"""))
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        Assert.Equal(7, instructions.Count);

        Assert.Equal("iroha.set_key_value", instructions[0].WireId);
        var setNftPayload = SkipNoritoHeader(instructions[0].Payload);
        Assert.Equal(3u, BinaryPrimitives.ReadUInt32LittleEndian(setNftPayload[..4]));
        var setNftFields = ReadVariantFields(setNftPayload);
        var setNftObject = ReadField(setNftFields, out var setNftOffsetAfterObject);
        var setNftDomain = ReadDomainId(ReadField(setNftObject, out var setNftOffsetAfterDomain));
        var setNftName = ReadNoritoString(ReadField(setNftObject[setNftOffsetAfterDomain..], out _));
        var setNftKey = ReadNoritoString(ReadField(setNftFields[(setNftOffsetAfterObject)..], out var setNftOffsetAfterKey));
        var setNftValue = ReadWrappedString(ReadField(setNftFields[(setNftOffsetAfterObject + setNftOffsetAfterKey)..], out _));
        Assert.Equal("wonderland.universal", setNftDomain);
        Assert.Equal("dragon", setNftName);
        Assert.Equal("rarity", setNftKey);
        Assert.Equal("\"legendary\"", setNftValue);

        Assert.Equal("iroha.remove_key_value", instructions[1].WireId);
        var removeNftPayload = SkipNoritoHeader(instructions[1].Payload);
        Assert.Equal(3u, BinaryPrimitives.ReadUInt32LittleEndian(removeNftPayload[..4]));
        var removeNftFields = ReadVariantFields(removeNftPayload);
        var removeNftObject = ReadField(removeNftFields, out var removeNftOffsetAfterObject);
        var removeNftDomain = ReadDomainId(ReadField(removeNftObject, out var removeNftOffsetAfterDomain));
        var removeNftName = ReadNoritoString(ReadField(removeNftObject[removeNftOffsetAfterDomain..], out _));
        var removeNftKey = ReadNoritoString(ReadField(removeNftFields[(removeNftOffsetAfterObject)..], out _));
        Assert.Equal("wonderland.universal", removeNftDomain);
        Assert.Equal("dragon", removeNftName);
        Assert.Equal("legacy_flag", removeNftKey);

        Assert.Equal("iroha.set_key_value", instructions[2].WireId);
        var setTriggerPayload = SkipNoritoHeader(instructions[2].Payload);
        Assert.Equal(4u, BinaryPrimitives.ReadUInt32LittleEndian(setTriggerPayload[..4]));
        var setTriggerFields = ReadVariantFields(setTriggerPayload);
        var setTriggerId = ReadWrappedString(ReadField(setTriggerFields, out var setTriggerOffsetAfterObject));
        var setTriggerKey = ReadNoritoString(ReadField(setTriggerFields[(setTriggerOffsetAfterObject)..], out var setTriggerOffsetAfterKey));
        var setTriggerValue = ReadWrappedString(ReadField(setTriggerFields[(setTriggerOffsetAfterObject + setTriggerOffsetAfterKey)..], out _));
        Assert.Equal("settlement_window", setTriggerId);
        Assert.Equal("mode", setTriggerKey);
        Assert.Equal("\"strict\"", setTriggerValue);

        Assert.Equal("iroha.remove_key_value", instructions[3].WireId);
        var removeTriggerPayload = SkipNoritoHeader(instructions[3].Payload);
        Assert.Equal(4u, BinaryPrimitives.ReadUInt32LittleEndian(removeTriggerPayload[..4]));
        var removeTriggerFields = ReadVariantFields(removeTriggerPayload);
        var removeTriggerId = ReadWrappedString(ReadField(removeTriggerFields, out var removeTriggerOffsetAfterObject));
        var removeTriggerKey = ReadNoritoString(ReadField(removeTriggerFields[(removeTriggerOffsetAfterObject)..], out _));
        Assert.Equal("settlement_window", removeTriggerId);
        Assert.Equal("legacy_flag", removeTriggerKey);

        Assert.Equal("iroha.mint", instructions[4].WireId);
        var mintTriggerPayload = SkipNoritoHeader(instructions[4].Payload);
        Assert.Equal(1u, BinaryPrimitives.ReadUInt32LittleEndian(mintTriggerPayload[..4]));
        var mintTriggerFields = ReadVariantFields(mintTriggerPayload);
        var mintTriggerRepetitions = BinaryPrimitives.ReadUInt32LittleEndian(ReadField(mintTriggerFields, out var mintTriggerOffsetAfterRepetitions));
        var mintTriggerId = ReadWrappedString(ReadField(mintTriggerFields[(mintTriggerOffsetAfterRepetitions)..], out _));
        Assert.Equal(3u, mintTriggerRepetitions);
        Assert.Equal("settlement_window", mintTriggerId);

        Assert.Equal("iroha.burn", instructions[5].WireId);
        var burnTriggerPayload = SkipNoritoHeader(instructions[5].Payload);
        Assert.Equal(1u, BinaryPrimitives.ReadUInt32LittleEndian(burnTriggerPayload[..4]));
        var burnTriggerFields = ReadVariantFields(burnTriggerPayload);
        var burnTriggerRepetitions = BinaryPrimitives.ReadUInt32LittleEndian(ReadField(burnTriggerFields, out var burnTriggerOffsetAfterRepetitions));
        var burnTriggerId = ReadWrappedString(ReadField(burnTriggerFields[(burnTriggerOffsetAfterRepetitions)..], out _));
        Assert.Equal(1u, burnTriggerRepetitions);
        Assert.Equal("settlement_window", burnTriggerId);

        Assert.Equal("iroha.execute_trigger", instructions[6].WireId);
        var executeTriggerPayload = SkipNoritoHeader(instructions[6].Payload);
        var executeTriggerId = ReadWrappedString(ReadField(executeTriggerPayload, out var executeTriggerOffsetAfterId));
        var executeTriggerArgs = ReadWrappedString(ReadField(executeTriggerPayload[executeTriggerOffsetAfterId..], out _));
        Assert.Equal("settlement_window", executeTriggerId);
        Assert.Equal("{\"force\":true}", executeTriggerArgs);

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    [Fact]
    public void BuildSignedDefensivelyCopiesJsonInstructionPayloads()
    {
        var assetValue = MutableInstructionJsonPayload("asset");
        var domainValue = MutableInstructionJsonPayload("domain");
        var accountValue = MutableInstructionJsonPayload("account");
        var assetDefinitionValue = MutableInstructionJsonPayload("asset-definition");
        var nftValue = MutableInstructionJsonPayload("nft");
        var triggerReplacementValue = MutableInstructionJsonPayload("trigger-init");
        var executeReplacementArgs = MutableInstructionJsonPayload("execute-init");

        var setAsset = TransactionInstruction.SetAssetKeyValue(
            FixtureAssetDefinitionId,
            FixtureAccountId,
            "display_name",
            assetValue);
        var setDomain = TransactionInstruction.SetDomainKeyValue("wonderland.universal", "display_name", domainValue);
        var setAccount = TransactionInstruction.SetAccountKeyValue(FixtureAccountId, "display_name", accountValue);
        var setAssetDefinition = TransactionInstruction.SetAssetDefinitionKeyValue(
            FixtureAssetDefinitionId,
            "ticker",
            assetDefinitionValue);
        var setNft = TransactionInstruction.SetNftKeyValue("dragon$wonderland.universal", "rarity", nftValue);
        var setTrigger = TransactionInstruction.SetTriggerKeyValue(
            "settlement_window",
            "mode",
            MutableInstructionJsonPayload("trigger-placeholder")) with
        {
            Value = triggerReplacementValue,
        };
        var executeTrigger = TransactionInstruction.ExecuteTrigger(
            "settlement_window",
            MutableInstructionJsonPayload("execute-placeholder")) with
        {
            Args = executeReplacementArgs,
        };

        var builder = NewTransactionBuilder()
            .AddInstruction(setAsset)
            .AddInstruction(setDomain)
            .AddInstruction(setAccount)
            .AddInstruction(setAssetDefinition)
            .AddInstruction(setNft)
            .AddInstruction(setTrigger)
            .AddInstruction(executeTrigger)
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17);

        MutateInstructionJsonPayload(assetValue, "asset-input-mutated");
        MutateInstructionJsonPayload(domainValue, "domain-input-mutated");
        MutateInstructionJsonPayload(accountValue, "account-input-mutated");
        MutateInstructionJsonPayload(assetDefinitionValue, "asset-definition-input-mutated");
        MutateInstructionJsonPayload(nftValue, "nft-input-mutated");
        MutateInstructionJsonPayload(triggerReplacementValue, "trigger-input-mutated");
        MutateInstructionJsonPayload(executeReplacementArgs, "execute-input-mutated");

        MutateInstructionJsonPayload(setAsset.Value!.AsObject(), "asset-getter-mutated");
        MutateInstructionJsonPayload(setDomain.Value!.AsObject(), "domain-getter-mutated");
        MutateInstructionJsonPayload(setAccount.Value!.AsObject(), "account-getter-mutated");
        MutateInstructionJsonPayload(setAssetDefinition.Value!.AsObject(), "asset-definition-getter-mutated");
        MutateInstructionJsonPayload(setNft.Value!.AsObject(), "nft-getter-mutated");
        MutateInstructionJsonPayload(setTrigger.Value!.AsObject(), "trigger-getter-mutated");
        MutateInstructionJsonPayload(executeTrigger.Args!.AsObject(), "execute-getter-mutated");

        var envelope = builder.BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        Assert.Equal(7, instructions.Count);
        Assert.Equal(ExpectedInstructionJsonPayload("asset"), ReadSetJsonPayload(instructions[0].Payload, prefixLength: 0));
        Assert.Equal(ExpectedInstructionJsonPayload("domain"), ReadSetJsonPayload(instructions[1].Payload, prefixLength: 4));
        Assert.Equal(ExpectedInstructionJsonPayload("account"), ReadSetJsonPayload(instructions[2].Payload, prefixLength: 4));
        Assert.Equal(
            ExpectedInstructionJsonPayload("asset-definition"),
            ReadSetJsonPayload(instructions[3].Payload, prefixLength: 4));
        Assert.Equal(ExpectedInstructionJsonPayload("nft"), ReadSetJsonPayload(instructions[4].Payload, prefixLength: 4));
        Assert.Equal(
            ExpectedInstructionJsonPayload("trigger-init"),
            ReadSetJsonPayload(instructions[5].Payload, prefixLength: 4));
        Assert.Equal(ExpectedInstructionJsonPayload("execute-init"), ReadExecuteTriggerJsonPayload(instructions[6].Payload));

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));

        static JsonObject MutableInstructionJsonPayload(string label)
        {
            return new JsonObject
            {
                ["tags"] = new JsonArray("stable"),
                ["nested"] = new JsonObject
                {
                    ["enabled"] = true,
                },
                ["label"] = label,
            };
        }

        static string ExpectedInstructionJsonPayload(string label)
        {
            return "{\"label\":\"" + label + "\",\"nested\":{\"enabled\":true},\"tags\":[\"stable\"]}";
        }

        static void MutateInstructionJsonPayload(JsonObject payload, string label)
        {
            payload["label"] = label;
            payload["extra"] = true;
            payload["nested"]!.AsObject()["enabled"] = false;
            payload["tags"]!.AsArray()[0] = "mutated";
        }

        static string ReadSetJsonPayload(byte[] framedPayload, int prefixLength)
        {
            var payload = SkipNoritoHeader(framedPayload);
            if (prefixLength == 4)
            {
                payload = ReadVariantFields(payload);
                prefixLength = 0;
            }
            _ = ReadField(payload[prefixLength..], out var offsetAfterObject);
            _ = ReadField(payload[(prefixLength + offsetAfterObject)..], out var offsetAfterKey);
            return ReadWrappedString(ReadField(payload[(prefixLength + offsetAfterObject + offsetAfterKey)..], out _));
        }

        static string ReadExecuteTriggerJsonPayload(byte[] framedPayload)
        {
            var payload = SkipNoritoHeader(framedPayload);
            _ = ReadField(payload, out var offsetAfterTriggerId);
            return ReadWrappedString(ReadField(payload[offsetAfterTriggerId..], out _));
        }
    }

    [Fact]
    public void BuilderPublicSnapshotsDoNotMutateSignedState()
    {
        var metadataValue = new JsonObject
        {
            ["label"] = "initial",
            ["nested"] = new JsonObject
            {
                ["enabled"] = true,
            },
        };
        var builder = NewTransactionBuilder()
            .TransferAsset(FixtureAssetDefinitionId, "1", FixtureAccountId)
            .SetMetadata("trace", metadataValue)
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17);

        metadataValue["label"] = "input-mutated";
        metadataValue["nested"]!.AsObject()["enabled"] = false;

        var instructionsSnapshot = Assert.IsAssignableFrom<IList<TransactionInstruction>>(builder.Instructions);
        instructionsSnapshot[0] = TransactionInstruction.MintAsset(FixtureAssetDefinitionId, "99", FixtureAccountId);

        var metadataSnapshot = builder.Metadata;
        metadataSnapshot["trace"]!.AsObject()["label"] = "snapshot-mutated";
        metadataSnapshot["trace"]!.AsObject()["nested"]!.AsObject()["enabled"] = false;
        if (metadataSnapshot is IDictionary<string, JsonNode?> writableMetadata)
        {
            var mutationException = Record.Exception(() =>
            {
                writableMetadata["injected"] = JsonValue.Create("bad");
            });
            Assert.True(
                mutationException is null or NotSupportedException,
                $"Unexpected metadata snapshot mutation exception: {mutationException}");
        }

        var envelope = builder.BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        var instruction = Assert.Single(instructions);
        Assert.Equal("iroha.transfer", instruction.WireId);

        var metadata = ReadEncodedMetadata(envelope.PayloadBytes);
        var entry = Assert.Single(metadata);
        Assert.Equal("trace", entry.Key);
        Assert.Equal("{\"label\":\"initial\",\"nested\":{\"enabled\":true}}", entry.Value);
        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    private static void AssertSignedEnvelopeStructure(SignedTransactionEnvelope envelope, byte[] privateKeySeed)
    {
        Assert.Equal(1, envelope.VersionedNoritoBytes[0]);
        Assert.Equal(envelope.SignedTransactionBytes, envelope.VersionedNoritoBytes[1..]);
        Assert.Equal(ComputeTransactionHash(envelope.PayloadBytes), envelope.TransactionHash);

        var signatureField = ReadField(envelope.SignedTransactionBytes, out var offsetAfterSignature);
        var payloadField = ReadField(envelope.SignedTransactionBytes[offsetAfterSignature..], out var offsetAfterPayload);
        var multisigField = ReadField(
            envelope.SignedTransactionBytes[(offsetAfterSignature + offsetAfterPayload)..],
            out var offsetAfterMultisig);
        var witnessField = ReadField(
            envelope.SignedTransactionBytes[(offsetAfterSignature + offsetAfterPayload + offsetAfterMultisig)..],
            out var offsetAfterWitness);

        Assert.Equal(envelope.PayloadBytes, payloadField);
        Assert.Equal(new byte[] { 0 }, multisigField);
        Assert.Equal(
            envelope.SignedTransactionBytes.Length,
            offsetAfterSignature + offsetAfterPayload + offsetAfterMultisig + offsetAfterWitness);
        // The fourth field is the signer's single-key witness, and it builds the authority.
        var signerWitness = new WireSingleKeyWitness(CurveId.Ed25519, Ed25519Signer.GetPublicKey(privateKeySeed));
        Assert.Equal(AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, signerWitness), witnessField);
        Assert.True(AuthorityWitnessCodec.Binds(
            signerWitness,
            AccountIdCodec.Decode(
                TransactionWireCodec.PayloadAuthorityField(envelope.PayloadBytes, "payloadBytes", NoritoWireLayout.Compact),
                "authority",
                "payloadBytes",
                NoritoWireLayout.Compact)));

        var payloadOffset = 0;
        for (var fieldIndex = 0; fieldIndex < 8; fieldIndex++)
        {
            _ = ReadField(envelope.PayloadBytes.AsSpan(payloadOffset), out var consumed);
            payloadOffset += consumed;
        }
        var proofAttachments = ReadField(
            envelope.PayloadBytes.AsSpan(payloadOffset),
            out var attachmentsConsumed);
        Assert.Equal(new byte[] { 0 }, proofAttachments);
        Assert.Equal(envelope.PayloadBytes.Length, payloadOffset + attachmentsConsumed);

        var signatureVector = ReadField(signatureField, out var signatureVectorConsumed);
        Assert.Equal(signatureField.Length, signatureVectorConsumed);
        var signature = DecodeConstVec(signatureVector);
        var payloadHash = IrohaHash.Hash(envelope.PayloadBytes);
        var publicKey = Ed25519Signer.GetPublicKey(privateKeySeed);
        Assert.True(Ed25519Signer.Verify(payloadHash, signature, publicKey));
    }

    private static void AssertArgumentException(string paramName, Action action)
    {
        var exception = Assert.Throws<ArgumentException>(action);
        Assert.Equal(paramName, exception.ParamName);
    }

    private static byte[] ComputeTransactionHash(ReadOnlySpan<byte> payloadBytes)
    {
        var entrypoint = new CanonicalNoritoWriter();
        entrypoint.WriteUInt32LittleEndian(0);
        entrypoint.WriteField(payloadBytes);
        return IrohaHash.Hash(entrypoint.ToArray());
    }

    /// <summary>A single-key witness for the hand-built signed transactions below.</summary>
    private static WireSingleKeyWitness TestWitness =>
        new(CurveId.Ed25519, Ed25519Signer.GetPublicKey(Enumerable.Repeat((byte)0x35, 32).ToArray()));

    /// <summary>
    /// A payload whose authority (its second field) <see cref="TestWitness"/> builds, so a signed
    /// transaction carrying that witness passes the section 5.2 binding; <paramref name="tail"/>
    /// follows the authority unchanged.
    /// </summary>
    private static byte[] BoundPayload(params byte[] tail)
    {
        var writer = new CanonicalNoritoWriter();
        writer.WriteField([]);
        writer.WriteField(AccountIdCodec.Encode(NoritoWireLayout.Compact, AccountIdCodec.FromWitness(TestWitness)));
        return [.. writer.ToArray(), .. tail];
    }

    private static byte[] BuildSignedTransactionBytes(
        byte[] signatureBytes,
        byte[] payloadBytes,
        byte[]? multisig = null,
        byte[]? witness = null)
    {
        var transactionSignature = new CanonicalNoritoWriter();
        transactionSignature.WriteField(EncodeConstVec(signatureBytes));

        var signedTransaction = new CanonicalNoritoWriter();
        signedTransaction.WriteField(transactionSignature.ToArray());
        signedTransaction.WriteField(payloadBytes);
        signedTransaction.WriteField(multisig ?? [0]);
        signedTransaction.WriteField(witness ?? AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, TestWitness));
        return signedTransaction.ToArray();
    }

    private static byte[] VersionSignedTransactionBytes(byte[] signedTransactionBytes)
    {
        var versioned = new byte[signedTransactionBytes.Length + 1];
        versioned[0] = 1;
        signedTransactionBytes.CopyTo(versioned.AsSpan(1));
        return versioned;
    }

    private static byte[] BuildLegacySignedTransactionBytes(
        byte[] signatureBytes,
        byte[] payloadBytes)
    {
        var transactionSignature = new CanonicalNoritoWriter();
        transactionSignature.WriteField(EncodeConstVec(signatureBytes));

        var signedTransaction = new CanonicalNoritoWriter();
        signedTransaction.WriteField(transactionSignature.ToArray());
        signedTransaction.WriteField(payloadBytes);
        signedTransaction.WriteField([0]);
        signedTransaction.WriteField(AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, TestWitness));
        signedTransaction.WriteField([0]);
        return signedTransaction.ToArray();
    }

    private static byte[] EncodeConstVec(byte[] value)
    {
        var writer = new CanonicalNoritoWriter();
        writer.WriteSequenceLength((ulong)value.Length);
        foreach (var item in value)
        {
            writer.WriteField([item]);
        }

        return writer.ToArray();
    }

    private static TransactionBuilder NewTransactionBuilder()
    {
        return new TransactionBuilder(FixtureNetworkId, FixtureAccountId, EmptyAuthorityFeePayment);
    }

    private static void AssertArgumentDiagnostic(
        string expectedMessage,
        string expectedParameterName,
        Action action)
    {
        var error = Assert.ThrowsAny<ArgumentException>(action);
        Assert.Equal(expectedParameterName, error.ParamName);
        Assert.True(
            error.Message.Length >= expectedMessage.Length
            && (error.Message.Length == expectedMessage.Length
                || error.Message[expectedMessage.Length] == ' '
                || error.Message[expectedMessage.Length] == '.'
                || error.Message[expectedMessage.Length] == ':'),
            $"unexpected diagnostic suffix: {error.Message}");
        Assert.Equal(expectedMessage, error.Message[..expectedMessage.Length]);
    }

    public static IEnumerable<object[]> NonExactInstructionFieldCases()
    {
        yield return
        [
            "transfer asset definition",
            (Action<TransactionBuilder>)(builder => builder.TransferAsset(
                " " + FixtureAssetDefinitionId,
                "1",
                FixtureAccountId)),
        ];
        yield return
        [
            "transfer quantity",
            (Action<TransactionBuilder>)(builder => builder.TransferAsset(
                FixtureAssetDefinitionId,
                "1 ",
                FixtureAccountId)),
        ];
        yield return
        [
            "transfer destination",
            (Action<TransactionBuilder>)(builder => builder.TransferAsset(
                FixtureAssetDefinitionId,
                "1",
                FixtureAccountId + " ")),
        ];
        yield return
        [
            "mint asset definition",
            (Action<TransactionBuilder>)(builder => builder.MintAsset(
                FixtureAssetDefinitionId + "\u0000",
                "1",
                FixtureAccountId)),
        ];
        yield return
        [
            "mint quantity",
            (Action<TransactionBuilder>)(builder => builder.MintAsset(
                FixtureAssetDefinitionId,
                "\u00A01",
                FixtureAccountId)),
        ];
        yield return
        [
            "mint destination",
            (Action<TransactionBuilder>)(builder => builder.MintAsset(
                FixtureAssetDefinitionId,
                "1",
                FixtureAccountId + "\u0000")),
        ];
        yield return
        [
            "burn asset definition",
            (Action<TransactionBuilder>)(builder => builder.BurnAsset(
                " " + FixtureAssetDefinitionId,
                "1",
                FixtureAccountId)),
        ];
        yield return
        [
            "burn quantity",
            (Action<TransactionBuilder>)(builder => builder.BurnAsset(
                FixtureAssetDefinitionId,
                "1\u0000",
                FixtureAccountId)),
        ];
        yield return
        [
            "burn destination",
            (Action<TransactionBuilder>)(builder => builder.BurnAsset(
                FixtureAssetDefinitionId,
                "1",
                " " + FixtureAccountId)),
        ];
        yield return
        [
            "transfer quantity internal whitespace",
            (Action<TransactionBuilder>)(builder => builder.TransferAsset(
                FixtureAssetDefinitionId,
                "1 0",
                FixtureAccountId)),
        ];
        yield return
        [
            "domain id",
            (Action<TransactionBuilder>)(builder => builder.TransferDomain(" wonderland.universal", FixtureAccountId)),
        ];
        yield return
        [
            "domain id internal whitespace",
            (Action<TransactionBuilder>)(builder => builder.TransferDomain("wonder land.universal", FixtureAccountId)),
        ];
        yield return
        [
            "domain transfer destination",
            (Action<TransactionBuilder>)(builder => builder.TransferDomain("wonderland.universal", FixtureAccountId + " ")),
        ];
        yield return
        [
            "asset-definition transfer id",
            (Action<TransactionBuilder>)(builder => builder.TransferAssetDefinition(
                FixtureAssetDefinitionId + " ",
                FixtureAccountId)),
        ];
        yield return
        [
            "asset-definition transfer destination",
            (Action<TransactionBuilder>)(builder => builder.TransferAssetDefinition(
                FixtureAssetDefinitionId,
                "\u00A0" + FixtureAccountId)),
        ];
        yield return
        [
            "nft id",
            (Action<TransactionBuilder>)(builder => builder.TransferNft("dragon$wonderland.universal ", FixtureAccountId)),
        ];
        yield return
        [
            "nft transfer destination",
            (Action<TransactionBuilder>)(builder => builder.TransferNft("dragon$wonderland.universal", FixtureAccountId + "\u0000")),
        ];
        yield return
        [
            "asset metadata key",
            (Action<TransactionBuilder>)(builder => builder.SetAssetKeyValue(
                FixtureAssetDefinitionId,
                FixtureAccountId,
                " display_name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "asset metadata key internal whitespace",
            (Action<TransactionBuilder>)(builder => builder.SetAssetKeyValue(
                FixtureAssetDefinitionId,
                FixtureAccountId,
                "display name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "asset metadata asset definition",
            (Action<TransactionBuilder>)(builder => builder.SetAssetKeyValue(
                FixtureAssetDefinitionId + " ",
                FixtureAccountId,
                "display_name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "asset metadata account",
            (Action<TransactionBuilder>)(builder => builder.SetAssetKeyValue(
                FixtureAssetDefinitionId,
                FixtureAccountId + "\u0000",
                "display_name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "remove asset metadata key",
            (Action<TransactionBuilder>)(builder => builder.RemoveAssetKeyValue(
                FixtureAssetDefinitionId,
                FixtureAccountId,
                "display_name\u0000")),
        ];
        yield return
        [
            "remove asset metadata asset definition",
            (Action<TransactionBuilder>)(builder => builder.RemoveAssetKeyValue(
                " " + FixtureAssetDefinitionId,
                FixtureAccountId,
                "display_name")),
        ];
        yield return
        [
            "remove asset metadata account",
            (Action<TransactionBuilder>)(builder => builder.RemoveAssetKeyValue(
                FixtureAssetDefinitionId,
                "\u00A0" + FixtureAccountId,
                "display_name")),
        ];
        yield return
        [
            "domain metadata key",
            (Action<TransactionBuilder>)(builder => builder.SetDomainKeyValue(
                "wonderland.universal",
                "display_name ",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "domain metadata id",
            (Action<TransactionBuilder>)(builder => builder.SetDomainKeyValue(
                "wonderland\u0000.universal",
                "display_name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "remove domain metadata key",
            (Action<TransactionBuilder>)(builder => builder.RemoveDomainKeyValue(
                "wonderland.universal",
                "\u00A0display_name")),
        ];
        yield return
        [
            "remove domain metadata id",
            (Action<TransactionBuilder>)(builder => builder.RemoveDomainKeyValue(
                " wonderland.universal",
                "display_name")),
        ];
        yield return
        [
            "account metadata account",
            (Action<TransactionBuilder>)(builder => builder.SetAccountKeyValue(
                " " + FixtureAccountId,
                "display_name",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "account metadata key",
            (Action<TransactionBuilder>)(builder => builder.SetAccountKeyValue(
                FixtureAccountId,
                "display_name ",
                JsonValue.Create("Treasury buffer"))),
        ];
        yield return
        [
            "remove account metadata account",
            (Action<TransactionBuilder>)(builder => builder.RemoveAccountKeyValue(
                FixtureAccountId + "\u0000",
                "display_name")),
        ];
        yield return
        [
            "remove account metadata key",
            (Action<TransactionBuilder>)(builder => builder.RemoveAccountKeyValue(
                FixtureAccountId,
                " display_name")),
        ];
        yield return
        [
            "asset-definition metadata id",
            (Action<TransactionBuilder>)(builder => builder.SetAssetDefinitionKeyValue(
                "\u00A0" + FixtureAssetDefinitionId,
                "ticker",
                JsonValue.Create("XOR"))),
        ];
        yield return
        [
            "asset-definition metadata key",
            (Action<TransactionBuilder>)(builder => builder.SetAssetDefinitionKeyValue(
                FixtureAssetDefinitionId,
                "ticker\u0000",
                JsonValue.Create("XOR"))),
        ];
        yield return
        [
            "remove asset-definition metadata id",
            (Action<TransactionBuilder>)(builder => builder.RemoveAssetDefinitionKeyValue(
                FixtureAssetDefinitionId + " ",
                "ticker")),
        ];
        yield return
        [
            "remove asset-definition metadata key",
            (Action<TransactionBuilder>)(builder => builder.RemoveAssetDefinitionKeyValue(
                FixtureAssetDefinitionId,
                " ticker")),
        ];
        yield return
        [
            "nft metadata id",
            (Action<TransactionBuilder>)(builder => builder.SetNftKeyValue(
                " dragon$wonderland.universal",
                "rarity",
                JsonValue.Create("legendary"))),
        ];
        yield return
        [
            "nft metadata key",
            (Action<TransactionBuilder>)(builder => builder.SetNftKeyValue(
                "dragon$wonderland.universal",
                "rarity ",
                JsonValue.Create("legendary"))),
        ];
        yield return
        [
            "remove nft metadata id",
            (Action<TransactionBuilder>)(builder => builder.RemoveNftKeyValue(
                "dragon$wonderland.universal\u0000",
                "rarity")),
        ];
        yield return
        [
            "remove nft metadata key",
            (Action<TransactionBuilder>)(builder => builder.RemoveNftKeyValue(
                "dragon$wonderland.universal",
                "\u00A0rarity")),
        ];
        yield return
        [
            "trigger id",
            (Action<TransactionBuilder>)(builder => builder.SetTriggerKeyValue(
                " settlement_window",
                "mode",
                JsonValue.Create("strict"))),
        ];
        yield return
        [
            "trigger id internal whitespace",
            (Action<TransactionBuilder>)(builder => builder.SetTriggerKeyValue(
                "settlement window",
                "mode",
                JsonValue.Create("strict"))),
        ];
        yield return
        [
            "trigger key",
            (Action<TransactionBuilder>)(builder => builder.SetTriggerKeyValue(
                "settlement_window",
                "mode\u0000",
                JsonValue.Create("strict"))),
        ];
        yield return
        [
            "remove trigger id",
            (Action<TransactionBuilder>)(builder => builder.RemoveTriggerKeyValue(
                "settlement_window ",
                "mode")),
        ];
        yield return
        [
            "remove trigger key",
            (Action<TransactionBuilder>)(builder => builder.RemoveTriggerKeyValue(
                "settlement_window",
                " mode")),
        ];
        yield return
        [
            "mint trigger id",
            (Action<TransactionBuilder>)(builder => builder.MintTriggerRepetitions(
                1,
                "\u00A0settlement_window")),
        ];
        yield return
        [
            "burn trigger id",
            (Action<TransactionBuilder>)(builder => builder.BurnTriggerRepetitions(
                1,
                "settlement_window\u0000")),
        ];
        yield return
        [
            "execute trigger id",
            (Action<TransactionBuilder>)(builder => builder.ExecuteTrigger("settlement_window ")),
        ];
    }

    [Fact]
    public void AddInstructionAcceptsTransferFactories()
    {
        var builder = new TransactionBuilder(
            FixtureNetworkId,
            "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
            EmptyAuthorityFeePayment)
            .AddInstruction(TransactionInstruction.TransferDomain(
                "wonderland.universal",
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"))
            .AddInstruction(TransactionInstruction.TransferAssetDefinition(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"))
            .AddInstruction(TransactionInstruction.TransferNft(
                "dragon$wonderland.universal",
                "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"));

        Assert.Collection(
            builder.Instructions,
            instruction => Assert.IsType<TransferDomainInstruction>(instruction),
            instruction => Assert.IsType<TransferAssetDefinitionInstruction>(instruction),
            instruction => Assert.IsType<TransferNftInstruction>(instruction));
    }

    [Fact]
    public void BuildSignedEncodesDomainAssetDefinitionAndNftTransfers()
    {
        var authority = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";
        var destination = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E";

        var envelope = new TransactionBuilder(FixtureNetworkId, authority, EmptyAuthorityFeePayment)
            .TransferDomain("wonderland.universal", destination)
            .TransferAssetDefinition("62Fk4FPcMuLvW5QjDGNF2a4jAmjM", destination)
            .TransferNft("dragon$wonderland.universal", destination)
            .SetCreationTimeMilliseconds(1736000000000)
            .SetTimeToLiveMilliseconds(3500)
            .SetNonce(17)
            .BuildSigned(Convert.FromHexString(FixtureSeedHex));

        var instructions = ReadEncodedInstructions(envelope.PayloadBytes);
        Assert.Equal(3, instructions.Count);

        Assert.Equal("iroha.transfer", instructions[0].WireId);
        var domainTransferPayload = SkipNoritoHeader(instructions[0].Payload);
        Assert.Equal(0u, BinaryPrimitives.ReadUInt32LittleEndian(domainTransferPayload[..4]));
        var domainTransfer = ReadField(domainTransferPayload[4..], out var domainTransferFieldLength);
        Assert.Equal(domainTransferPayload.Length - 4, domainTransferFieldLength);
        _ = ReadField(domainTransfer, out var domainTransferOffsetAfterSource);
        var transferredDomain = ReadDomainId(ReadField(domainTransfer[domainTransferOffsetAfterSource..], out var domainTransferOffsetAfterObject));
        var domainTransferDestination = ReadField(domainTransfer[(domainTransferOffsetAfterSource + domainTransferOffsetAfterObject)..], out _);
        Assert.Equal("wonderland.universal", transferredDomain);
        Assert.NotEmpty(domainTransferDestination);

        Assert.Equal("iroha.transfer", instructions[1].WireId);
        var assetDefinitionTransferPayload = SkipNoritoHeader(instructions[1].Payload);
        Assert.Equal(1u, BinaryPrimitives.ReadUInt32LittleEndian(assetDefinitionTransferPayload[..4]));
        var assetDefinitionTransferFields = ReadVariantFields(assetDefinitionTransferPayload);
        _ = ReadField(assetDefinitionTransferFields, out var assetDefinitionTransferOffsetAfterSource);
        var transferredAssetDefinition = ReadField(assetDefinitionTransferFields[(assetDefinitionTransferOffsetAfterSource)..], out var assetDefinitionTransferOffsetAfterObject);
        var assetDefinitionTransferDestination = ReadField(assetDefinitionTransferFields[(assetDefinitionTransferOffsetAfterSource + assetDefinitionTransferOffsetAfterObject)..], out _);
        Assert.Equal(32, transferredAssetDefinition.Length);
        Assert.NotEmpty(assetDefinitionTransferDestination);

        Assert.Equal("iroha.transfer", instructions[2].WireId);
        var nftTransferPayload = SkipNoritoHeader(instructions[2].Payload);
        Assert.Equal(3u, BinaryPrimitives.ReadUInt32LittleEndian(nftTransferPayload[..4]));
        var nftTransferFields = ReadVariantFields(nftTransferPayload);
        _ = ReadField(nftTransferFields, out var nftTransferOffsetAfterSource);
        var transferredNft = ReadField(nftTransferFields[(nftTransferOffsetAfterSource)..], out var nftTransferOffsetAfterObject);
        var transferredNftDomain = ReadDomainId(ReadField(transferredNft, out var nftOffsetAfterDomain));
        var transferredNftName = ReadNoritoString(ReadField(transferredNft[nftOffsetAfterDomain..], out _));
        var nftTransferDestination = ReadField(nftTransferFields[(nftTransferOffsetAfterSource + nftTransferOffsetAfterObject)..], out _);
        Assert.Equal("wonderland.universal", transferredNftDomain);
        Assert.Equal("dragon", transferredNftName);
        Assert.NotEmpty(nftTransferDestination);

        AssertSignedEnvelopeStructure(envelope, Convert.FromHexString(FixtureSeedHex));
    }

    private static byte[] ReadVariantFields(ReadOnlySpan<byte> payload)
    {
        var fields = ReadField(payload[4..], out var consumed);
        Assert.Equal(payload.Length - 4, consumed);
        return fields;
    }

    private static string ReadWrappedString(ReadOnlySpan<byte> payload)
    {
        var field = ReadField(payload, out var consumed);
        Assert.Equal(payload.Length, consumed);
        return ReadNoritoString(field);
    }

    private static string ReadDomainId(ReadOnlySpan<byte> encoded)
    {
        var domain = ReadNoritoString(ReadField(encoded, out var domainLength));
        var dataspace = ReadNoritoString(ReadField(encoded[domainLength..], out var dataspaceLength));
        Assert.Equal(encoded.Length, domainLength + dataspaceLength);
        return domain + "." + dataspace;
    }

    private static byte[] ReadField(ReadOnlySpan<byte> bytes, out int consumed)
    {
        var reader = new CanonicalNoritoReader(
            bytes,
            "transaction-builder test payload",
            nameof(bytes));
        var field = reader.ReadField("field").ToArray();
        consumed = bytes.Length - reader.Remaining;
        return field;
    }

    private static void AssertNetworkDomain(ReadOnlySpan<byte> encoded)
    {
        Assert.True(encoded.Length >= sizeof(uint), "transaction domain must include its enum tag");
        Assert.Equal(0u, BinaryPrimitives.ReadUInt32LittleEndian(encoded[..sizeof(uint)]));
        var networkId = ReadField(encoded[sizeof(uint)..], out var consumed);
        Assert.Equal(encoded.Length - sizeof(uint), consumed);
        Assert.Equal(
            FixtureNetworkId.ToBytes(),
            networkId);
    }

    private static byte[] DecodeConstVec(ReadOnlySpan<byte> bytes)
    {
        var count = checked((int)BinaryPrimitives.ReadUInt64LittleEndian(bytes[..8]));
        var output = new byte[count];
        var offset = 8;
        for (var index = 0; index < count; index++)
        {
            var item = ReadField(bytes[offset..], out var consumed);
            Assert.Single(item);
            output[index] = item[0];
            offset += consumed;
        }

        Assert.Equal(bytes.Length, offset);
        return output;
    }

    private static List<EncodedInstruction> ReadEncodedInstructions(ReadOnlySpan<byte> payloadBytes)
    {
        var networkDomain = ReadField(payloadBytes, out var offsetAfterNetworkDomain);
        AssertNetworkDomain(networkDomain);
        _ = ReadField(payloadBytes[offsetAfterNetworkDomain..], out var offsetAfterAuthority);
        _ = ReadField(payloadBytes[(offsetAfterNetworkDomain + offsetAfterAuthority)..], out var offsetAfterCreationTime);
        var executable = ReadField(payloadBytes[(offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime)..], out _);

        Assert.Equal(0u, BinaryPrimitives.ReadUInt32LittleEndian(executable[..4]));
        var instructionsBytes = ReadField(executable[4..], out _);
        var count = checked((int)BinaryPrimitives.ReadUInt64LittleEndian(instructionsBytes[..8]));
        var offset = 8;
        var instructions = new List<EncodedInstruction>(count);
        for (var index = 0; index < count; index++)
        {
            var encodedInstruction = ReadField(instructionsBytes[offset..], out var consumed);
            offset += consumed;

            var wireIdBytes = ReadField(encodedInstruction, out var offsetAfterWireId);
            var payloadBytesVec = ReadField(encodedInstruction[offsetAfterWireId..], out _);
            var payload = ReadNoritoBytes(payloadBytesVec);
            instructions.Add(new EncodedInstruction(ReadNoritoString(wireIdBytes), payload));
        }

        Assert.Equal(instructionsBytes.Length, offset);
        return instructions;
    }

    private static List<(string Key, string Value)> ReadEncodedMetadata(ReadOnlySpan<byte> payloadBytes)
    {
        var networkDomain = ReadField(payloadBytes, out var offsetAfterNetworkDomain);
        AssertNetworkDomain(networkDomain);
        _ = ReadField(payloadBytes[offsetAfterNetworkDomain..], out var offsetAfterAuthority);
        _ = ReadField(payloadBytes[(offsetAfterNetworkDomain + offsetAfterAuthority)..], out var offsetAfterCreationTime);
        _ = ReadField(payloadBytes[(offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime)..], out var offsetAfterExecutable);
        _ = ReadField(
            payloadBytes[(offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime + offsetAfterExecutable)..],
            out var offsetAfterTimeToLive);
        _ = ReadField(
            payloadBytes[
                (offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime + offsetAfterExecutable
                    + offsetAfterTimeToLive)..],
            out var offsetAfterNonce);
        _ = ReadField(
            payloadBytes[
                (offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime + offsetAfterExecutable
                    + offsetAfterTimeToLive + offsetAfterNonce)..],
            out var offsetAfterFeePayment);
        var metadataBytes = ReadField(
            payloadBytes[
                (offsetAfterNetworkDomain + offsetAfterAuthority + offsetAfterCreationTime + offsetAfterExecutable
                    + offsetAfterTimeToLive + offsetAfterNonce + offsetAfterFeePayment)..],
            out _);

        var count = checked((int)BinaryPrimitives.ReadUInt64LittleEndian(metadataBytes[..8]));
        var offset = 8;
        var metadata = new List<(string Key, string Value)>(count);
        for (var index = 0; index < count; index++)
        {
            var entryBytes = ReadField(metadataBytes[offset..], out var consumed);
            offset += consumed;

            var keyBytes = ReadField(entryBytes, out var offsetAfterKey);
            var valueField = ReadField(entryBytes[offsetAfterKey..], out _);
            var encodedJson = ReadField(valueField, out _);
            metadata.Add((ReadNoritoString(keyBytes), ReadNoritoString(encodedJson)));
        }

        Assert.Equal(metadataBytes.Length, offset);
        return metadata;
    }

    private static string ReadNoritoString(ReadOnlySpan<byte> bytes)
    {
        var encoded = ReadField(bytes, out var consumed);
        Assert.Equal(bytes.Length, consumed);
        return Encoding.UTF8.GetString(encoded);
    }

    private static byte[] ReadNoritoBytes(ReadOnlySpan<byte> bytes)
    {
        var length = checked((int)BinaryPrimitives.ReadUInt64LittleEndian(bytes[..8]));
        return bytes.Slice(8, length).ToArray();
    }

    private static byte[] SkipNoritoHeader(byte[] framedPayload)
    {
        Assert.True(framedPayload.Length >= NoritoHeader.EncodedLength);
        return framedPayload[NoritoHeader.EncodedLength..];
    }

    private sealed record EncodedInstruction(string WireId, byte[] Payload);

    private sealed class RecordingHandler : HttpMessageHandler
    {
        private readonly Func<HttpRequestMessage, HttpResponseMessage> responder;

        public RecordingHandler(Func<HttpRequestMessage, HttpResponseMessage> responder)
        {
            this.responder = responder;
        }

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            var response = responder(request);
            response.RequestMessage ??= request;
            return Task.FromResult(response);
        }
    }
}
