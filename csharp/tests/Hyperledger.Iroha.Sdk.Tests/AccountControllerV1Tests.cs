using System.Buffers.Binary;
using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Crypto;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Torii;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// Account controllers after the commitment flip (<c>specs/account_id_commitment.md</c>): the ID
/// commits to a key or policy and carries neither, so a controller is checked by building its ID.
/// </summary>
public sealed class AccountControllerV1Tests
{
    /// <summary>
    /// The Rust-owned multisig wire fixture. It is regenerated at the flip (section 9.1,
    /// <c>kotlin-fixture-gen multisig-accounts-v1</c>); until then its pre-flip addresses do not parse.
    /// </summary>
    [Fact]
    public void AllRustOwnedFullControllerFixturesMatchCanonicalWire()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, "Cargo.toml"))) directory = directory.Parent;
        Assert.NotNull(directory);
        using var fixture = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(directory.FullName, "fixtures/account/multisig_wire_v1.json")));
        var root = fixture.RootElement;
        Assert.Equal("iroha.account.multisig-wire.v1", root.GetProperty("schema").GetString());
        Assert.Equal(753, root.GetProperty("chain_discriminant").GetInt32());
        foreach (var item in root.GetProperty("positive").EnumerateArray())
        {
            var address = AccountAddress.Parse(item.GetProperty("i105").GetString()!, 753);
            Assert.Equal(Convert.FromHexString(item.GetProperty("canonical_address_hex").GetString()!), address.CanonicalBytes());
            var payload = Convert.FromHexString(item.GetProperty("account_id_payload_hex").GetString()!);
            Assert.Equal(address, ToriiSubmitValidation.RequireCanonicalAuthority(payload));
            Assert.Equal(payload, new TransactionEncodingContext(address.ToI105()).EncodeAccountId(address.ToI105()));
            var frame = Convert.FromHexString(item.GetProperty("account_id_frame_hex").GetString()!);
            var decoded = NoritoCodec.DecodeWithSchemaHash(frame.AsSpan(6, 16), frame);
            Assert.Equal(payload, decoded.Payload);
            var policy = item.GetProperty("policy");
            if (policy.ValueKind != JsonValueKind.Null)
            {
                // The ID is the commitment of the policy the fixture lists.
                var members = policy.GetProperty("members").EnumerateArray()
                    .Select(static member => (
                        (CurveId)member.GetProperty("curve_id").GetByte(),
                        Convert.FromHexString(member.GetProperty("public_key_hex").GetString()!),
                        member.GetProperty("weight").GetUInt16()))
                    .ToList();
                Assert.Equal(address, AccountAddress.FromMultisigPolicy(
                    policy.GetProperty("version").GetByte(),
                    policy.GetProperty("threshold").GetUInt16(),
                    members));
            }
        }

        foreach (var item in root.GetProperty("negative").EnumerateArray())
        {
            var payload = Convert.FromHexString(item.GetProperty("account_id_payload_hex").GetString()!);
            Assert.ThrowsAny<ArgumentException>(() => ToriiSubmitValidation.RequireCanonicalAuthority(payload));
        }
    }

    [Theory]
    [InlineData(CurveId.Ed25519, 1, 0, "ed25519", 32)]
    [InlineData(CurveId.Secp256k1, 4, 1, "secp256k1", 33)]
    [InlineData(CurveId.BlsNormal, 3, 2, "bls_normal", 48)]
    [InlineData(CurveId.BlsSmall, 5, 3, "bls_small", 96)]
    [InlineData(CurveId.MlDsa, 2, 4, "ml-dsa", 1952)]
    [InlineData(CurveId.Gost256A, 10, 5, "gost3410-2012-256-paramset-a", 64)]
    [InlineData(CurveId.Gost256B, 11, 6, "gost3410-2012-256-paramset-b", 64)]
    [InlineData(CurveId.Gost256C, 12, 7, "gost3410-2012-256-paramset-c", 64)]
    [InlineData(CurveId.Gost512A, 13, 8, "gost3410-2012-512-paramset-a", 128)]
    [InlineData(CurveId.Gost512B, 14, 9, "gost3410-2012-512-paramset-b", 128)]
    [InlineData(CurveId.MlDsa87, 16, 11, "ml-dsa-87", 2592)]
    [InlineData(CurveId.AigisSig2Sm3, 17, 12, "aigis-sig2-sm3", 1312)]
    public void PublishedCurveEnvelopesMapToFinalNoritoTags(CurveId curve, int curveId, int tag, string name, int length)
    {
        Assert.Equal(curveId, (byte)curve);
        Assert.Equal(name, AccountIdCommitment.AlgorithmName(curve));
        Assert.Equal((byte)tag, AccountIdCodec.PublicKeyWireTag(curve));

        // The single-key preimage carries the curve identifier, never the wire tag.
        var key = Enumerable.Repeat((byte)0x5A, length).ToArray();
        var preimage = AccountIdCommitment.SingleKeyPreimage(curve, key);
        Assert.Equal(AccountIdCommitment.HeaderSingleKey, preimage[0]);
        Assert.Equal(length > byte.MaxValue ? 2 : 0, preimage[1]);
        Assert.Equal((byte)curve, preimage[2]);
        var id = AccountIdCommitment.SingleKeyId(curve, key);
        Assert.Equal((byte)curve, id[1]);

        // Envelope refusals come before native admission.
        foreach (var invalid in new[] { new byte[length], new byte[length - 1], new byte[length + 1] })
        {
            Assert.Equal(
                AccountAddressErrorCode.InvalidPublicKey,
                Assert.Throws<AccountAddressException>(() => AccountAddress.FromPublicKey(invalid, curve)).Code);
        }
    }

    [Fact]
    public void CanonicalAccountParsersRejectSurroundingUnicodeWhitespace()
    {
        using var vectors = CommitmentVectors.Load();
        var literal = CommitmentVectors.Positive(vectors.RootElement, "V1").GetProperty("i105").GetProperty("sora").GetString()!;
        Assert.NotNull(AccountAddress.Parse(literal));
        foreach (var whitespace in new[] { " ", "\t", "\r\n", " ", " ", " ", "　" })
        foreach (var invalid in new[] { whitespace + literal, literal + whitespace })
            Assert.Equal(AccountAddressErrorCode.UnsupportedAddressFormat,
                Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(invalid)).Code);
    }

    [Fact]
    public void CanonicalAuthorityRefusesTheRetiredControllerEnum()
    {
        var oversizedKey = new CanonicalNoritoWriter();
        oversizedKey.WriteUInt64LittleEndian((ulong)ushort.MaxValue + 2);
        var authority = new CanonicalNoritoWriter();
        authority.WriteUInt32LittleEndian(0);
        authority.WriteField(oversizedKey.ToArray());
        Assert.ThrowsAny<ArgumentException>(() => ToriiSubmitValidation.RequireCanonicalAuthority(authority.ToArray()));

        var key = new CanonicalNoritoWriter();
        key.WriteSequenceLength(1 + (ulong)Ed25519Signer.PublicKeyLength);
        key.WriteByteElements([0, .. Keys(1)[0]]);
        var single = new CanonicalNoritoWriter();
        single.WriteUInt32LittleEndian(0);
        single.WriteField(key.ToArray());
        foreach (var bytes in new[] { single.ToArray(), new byte[] { 0, 0, 0, 0 }, new byte[] { 2, 0, 0, 0 }, new byte[] { 0, 0, 0, 0, 0 } })
            Assert.ThrowsAny<ArgumentException>(() => ToriiSubmitValidation.RequireCanonicalAuthority(bytes));
    }

    [Fact]
    public void CanonicalAuthorityRejectsTruncatedTrailingAndNoncanonicalFraming()
    {
        using var vectors = CommitmentVectors.Load();
        var address = AccountAddress.FromCanonicalHex(
            CommitmentVectors.Positive(vectors.RootElement, "V1").GetProperty("canonical_hex").GetString()!);
        var canonical = new TransactionEncodingContext(address.ToI105()).EncodeAccountId(address.ToI105());
        Assert.Equal(address, ToriiSubmitValidation.RequireCanonicalAuthority(canonical));

        var id = address.CanonicalBytes();
        byte[] retiredHeader = [.. canonical];
        retiredHeader[8] = 0x02;
        byte[] reservedCurve = [.. canonical];
        reservedCurve[9] = 0;
        byte[] shortCount = [.. canonical];
        shortCount[0] = 49;
        foreach (var malformed in new[]
        {
            Array.Empty<byte>(),
            new byte[] { 0 },
            canonical[..^1],
            canonical.Concat(new byte[] { 0 }).ToArray(),
            retiredHeader,
            reservedCurve,
            shortCount,
            TransactionWireCodec.EncodeBytesVec(NoritoWireLayout.Dense, id),
            TransactionWireCodec.EncodeConstVec(NoritoWireLayout.Compact, id),
        })
            Assert.ThrowsAny<ArgumentException>(() => ToriiSubmitValidation.RequireCanonicalAuthority(malformed));
    }

    [Fact]
    public void PublicAccountConstructorsRequireCompleteNativeAdmission()
    {
        var key = Keys(1)[0];
        if (AccountAddressNative.IsAvailable)
            Assert.NotNull(AccountAddress.FromPublicKey(key));
        else
            Assert.Equal(AccountAddressErrorCode.NativeBridgeUnavailable,
                Assert.Throws<AccountAddressException>(() => AccountAddress.FromPublicKey(key)).Code);
    }

    [Fact]
    public void CompleteNativeAdmissionRejectsMalformedCurvePoints()
    {
        Assert.True(AccountAddressNative.IsAvailable, "The final SDK requires the real ABI-34 key admission export.");
        var cases = new List<(CurveId Curve, byte[] Key)>
        {
            (CurveId.Ed25519, new byte[] { 1 }.Concat(new byte[31]).ToArray()),
            (CurveId.Ed25519, Enumerable.Repeat((byte)255, 32).ToArray()),
            (CurveId.Secp256k1, new byte[] { 2 }.Concat(Enumerable.Repeat((byte)255, 32)).ToArray()),
            (CurveId.BlsNormal, Enumerable.Repeat((byte)255, 48).ToArray()),
            (CurveId.BlsSmall, Enumerable.Repeat((byte)255, 96).ToArray()),
            (CurveId.Sm2, new byte[] { 0, 0, 4 }.Concat(Enumerable.Repeat((byte)255, 64)).ToArray()),
        };
        foreach (var curve in new[] { CurveId.Gost256A, CurveId.Gost256B, CurveId.Gost256C, CurveId.Gost512A, CurveId.Gost512B })
            cases.Add((curve, Enumerable.Repeat((byte)255, curve is CurveId.Gost512A or CurveId.Gost512B ? 128 : 64).ToArray()));
        foreach (var (curve, key) in cases)
        {
            var error = Assert.Throws<AccountAddressException>(() => AccountAddress.FromPublicKey(key, curve));
            Assert.Equal(AccountAddressErrorCode.InvalidPublicKey, error.Code);

            // An ID never carries the key, so parsing one admits no key: the digest is opaque.
            var id = AccountIdCommitment.SingleKeyId(curve, key);
            Assert.Equal(id, AccountAddress.FromCanonicalBytes(id).CanonicalBytes());
        }
    }

    [Fact]
    public void FullMultisigControllerEncodesCanonicalMembersThresholdAndWeights()
    {
        var keys = Keys(2);
        var address = Address(2, [(keys[0], 1), (keys[1], 2)]);
        Assert.Equal(AddressClass.MultiSig, address.AddressClass);
        Assert.Equal(AccountIdCommitment.HeaderMultisig, address.CanonicalBytes()[0]);
        Assert.Equal(0, address.CanonicalBytes()[1]);
        var encoded = new TransactionEncodingContext(address.ToI105()).EncodeAccountId(address.ToI105());
        Assert.Equal(address, ToriiSubmitValidation.RequireCanonicalAuthority(encoded));
        Assert.Equal((ulong)AccountAddress.IdLength, BinaryPrimitives.ReadUInt64LittleEndian(encoded));
        var weighted = Address(2, [(keys[0], 2), (keys[1], 1)]);
        var threshold = Address(1, [(keys[0], 1), (keys[1], 2)]);
        Assert.NotEqual(address, weighted);
        Assert.NotEqual(address, threshold);
        Assert.Equal(encoded, new TransactionEncodingContext(address.ToI105(42)).EncodeAccountId(address.ToI105(42)));
    }

    [Fact]
    public void AddressRejectsNoncanonicalOrderDuplicatesAndDegeneratePolicies()
    {
        var keys = Keys(2);
        foreach (var refused in new Func<AccountAddress>[]
        {
            () => Address(1, [(keys[1], 1), (keys[0], 1)]),
            () => Address(1, [(keys[0], 1), (keys[0], 2)]),
            () => Address(1, [(keys[0], 0)]),
            () => Address(2, [(keys[0], 1)]),
            () => Address(0, [(keys[0], 1)]),
            () => Address(1, []),
            () => AccountAddress.FromMultisigPolicy(2, 1, [(CurveId.Ed25519, keys[0], 1)]),
        })
        {
            Assert.Equal(
                AccountAddressErrorCode.InvalidMultisigPolicy,
                Assert.Throws<AccountAddressException>(refused).Code);
        }

        // A multisig ID with a non-zero curve byte does not parse.
        var bytes = Address(1, [(keys[0], 1)]).CanonicalBytes();
        bytes[1] = 1;
        Assert.Equal(
            AccountAddressErrorCode.InvalidCurveByte,
            Assert.Throws<AccountAddressException>(() => AccountAddress.FromCanonicalBytes(bytes)).Code);
    }

    [Fact]
    public void AccountControllerRetainsMoreThanOneByteOfMemberCount()
    {
        var keys = Keys(256);
        var members = keys.Select(static key => new AccountIdCommitmentMember(CurveId.Ed25519, key, 1)).ToList();
        var preimage = AccountIdCommitment.MultisigPreimage(1, 256, members);
        Assert.Equal(new byte[] { 1, 0 }, preimage[5..7]);
        var address = Address(256, keys.Select(static key => (key, (ushort)1)).ToArray());
        Assert.Equal(AccountIdCommitment.MultisigId(1, 256, members), address.CanonicalBytes());
        Assert.NotEqual(address, Address(255, keys[..255].Select(static key => (key, (ushort)1)).ToArray()));
    }

    private static byte[][] Keys(int count) => Enumerable.Range(1, count).Select(static index =>
    {
        var seed = new byte[32]; BinaryPrimitives.WriteInt32LittleEndian(seed, index);
        using var keyPair = Ed25519KeyPair.FromSeed(seed);
        return keyPair.PublicKey;
    }).OrderBy(static key => Convert.ToHexString(key), StringComparer.Ordinal).ToArray();

    private static AccountAddress Address(ushort threshold, (byte[] Key, ushort Weight)[] members) =>
        AccountAddress.FromMultisigPolicy(
            1,
            threshold,
            members.Select(static member => (CurveId.Ed25519, member.Key, member.Weight)).ToList());
}
