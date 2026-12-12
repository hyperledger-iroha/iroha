using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary><c>AccountIdCodec</c>, the owner of the account-id wire form: the 50 ID bytes as a byte string.</summary>
public sealed class AccountIdCodecTests
{
    [Fact]
    public void PublicKeyWireTagsMatchTheCommitmentVectors()
    {
        using var vectors = JsonDocument.Parse(File.ReadAllText(AccountIdWirePinTests.Fixture("id_commitment_vectors.json")));
        var checkedKeys = 0;
        foreach (var entry in vectors.RootElement.GetProperty("positive").EnumerateArray())
        {
            if (!entry.TryGetProperty("controller", out var controller))
            {
                continue;
            }

            JsonElement[] keys = controller.GetProperty("kind").GetString() == "single"
                ? [controller]
                : controller.GetProperty("members").EnumerateArray().ToArray();
            foreach (var key in keys)
            {
                var curve = key.GetProperty("curve_id").GetByte();
                var tag = key.GetProperty("public_key_wire_tag").GetByte();
                Assert.Equal(tag, AccountIdCodec.PublicKeyWireTag((CurveId)curve));
                Assert.Equal(curve, AccountIdCodec.CurveIdForPublicKeyWireTag(tag));
                checkedKeys++;
            }
        }

        Assert.True(checkedKeys >= 10, $"only {checkedKeys} keys checked");
    }

    [Fact]
    public void EveryCurveHasOneDistinctWireTag()
    {
        var tags = Enum.GetValues<CurveId>().Select(AccountIdCodec.PublicKeyWireTag).ToArray();
        Assert.Equal(tags.Length, tags.Distinct().Count());
        foreach (var curve in Enum.GetValues<CurveId>())
        {
            Assert.Equal((byte)curve, AccountIdCodec.CurveIdForPublicKeyWireTag(AccountIdCodec.PublicKeyWireTag(curve)));
        }

        var unknown = Assert.Throws<ArgumentException>(() => AccountIdCodec.CurveIdForPublicKeyWireTag(0xFF));
        Assert.Contains("algorithm is unknown", unknown.Message, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(NoritoWireLayout.Compact)]
    [InlineData(NoritoWireLayout.Dense)]
    public void DecodeIsTheStrictInverseOfEncode(NoritoWireLayout layout)
    {
        foreach (var (_, literal) in AccountIdWirePinTests.Accounts())
        {
            var account = AccountIdCodec.Parse(literal);
            var encoded = AccountIdCodec.Encode(layout, account);
            Assert.Equal(new TransactionEncodingContext(literal, layout).EncodeAccountId(literal), encoded);

            var decoded = AccountIdCodec.Decode(encoded, "AccountId", "account", layout);
            Assert.Equal(account, decoded);
            Assert.Equal(encoded, AccountIdCodec.Encode(layout, decoded));

            var trailing = Assert.Throws<ArgumentException>(
                () => AccountIdCodec.Decode([.. encoded, 0], "AccountId", "account", layout));
            Assert.Equal("account", trailing.ParamName);
        }
    }

    [Theory]
    [InlineData(NoritoWireLayout.Compact)]
    [InlineData(NoritoWireLayout.Dense)]
    public void AByteStringThatIsNotOneIdIsRefused(NoritoWireLayout layout)
    {
        var single = AccountIdWirePinTests.Accounts().First(static account => account.Name == "V1");
        var id = AccountIdCodec.Parse(single.Literal).CanonicalBytes();

        // Retired embedded layout (header 0x02), a short and a long ID, a reserved curve byte.
        byte[] retired = [0x02, .. id[1..]];
        byte[] reservedCurve = [.. id];
        reservedCurve[1] = 0;
        foreach (var (bytes, code) in new (byte[] Bytes, AccountAddressErrorCode Code)[]
        {
            (retired, AccountAddressErrorCode.InvalidNormVersion),
            (id[..^1], AccountAddressErrorCode.InvalidLength),
            ([.. id, 0], AccountAddressErrorCode.InvalidLength),
            (reservedCurve, AccountAddressErrorCode.InvalidCurveByte),
        })
        {
            var refused = Assert.Throws<ArgumentException>(() => AccountIdCodec.Decode(
                TransactionWireCodec.EncodeBytesVec(layout, bytes), "AccountId", "account", layout));
            Assert.Equal("account", refused.ParamName);
            Assert.Equal(code, Assert.IsType<AccountAddressException>(refused.InnerException).Code);
        }

        // The retired controller enum (tag 0, then the tagged key) is not a byte string of one ID.
        var controller = new CanonicalNoritoWriter(layout);
        controller.WriteEnumTag(0);
        controller.WriteField(TransactionWireCodec.EncodeConstVec(layout, [0, .. Enumerable.Repeat((byte)0xA1, 32)]));
        Assert.Throws<ArgumentException>(() => AccountIdCodec.Decode(controller.ToArray(), "AccountId", "account", layout));
    }

    [Fact]
    public void AnIdIsComparedWithTheKeyOrPolicyThatBuildsIt()
    {
        using var vectors = CommitmentVectors.Load();
        var v1 = CommitmentVectors.Positive(vectors.RootElement, "V1");
        var account = AccountAddress.FromCanonicalHex(v1.GetProperty("canonical_hex").GetString()!);
        var key = Convert.FromHexString(v1.GetProperty("controller").GetProperty("public_key_hex").GetString()!);
        Assert.True(AccountIdCodec.IsSingleKey(account, CurveId.Ed25519, key));
        Assert.False(AccountIdCodec.IsSingleKey(account, CurveId.Secp256k1, key));
        Assert.False(AccountIdCodec.IsSingleKey(account, (CurveId)6, key));
        key[0] ^= 1;
        Assert.False(AccountIdCodec.IsSingleKey(account, CurveId.Ed25519, key));

        var v5 = CommitmentVectors.Positive(vectors.RootElement, "V5");
        var policyAccount = AccountAddress.FromCanonicalHex(v5.GetProperty("canonical_hex").GetString()!);
        Assert.Equal(AddressClass.MultiSig, policyAccount.AddressClass);
        Assert.Null(policyAccount.CurveIdentifier);
        Assert.False(AccountIdCodec.IsSingleKey(policyAccount, CurveId.Ed25519, key));
        var members = CommitmentVectors.Members(v5.GetProperty("controller"));
        var witness = new WireMultisigWitness(
            1,
            v5.GetProperty("controller").GetProperty("threshold").GetUInt16(),
            members.Select(static member => new WireMultisigWitnessMember(member.Curve, member.PublicKey, member.Weight)).ToList());
        Assert.Equal(policyAccount, AccountIdCodec.FromWitness(witness));

        var reordered = witness with { Members = witness.Members.Reverse().ToList() };
        var malformed = Assert.Throws<ArgumentException>(() => AccountIdCodec.FromWitness(reordered));
        Assert.Equal(
            AccountAddressErrorCode.InvalidMultisigPolicy,
            Assert.IsType<AccountAddressException>(malformed.InnerException).Code);
    }

    [Fact]
    public void RequireCanonicalNamesTheParameter()
    {
        var refused = Assert.Throws<ArgumentException>(() => AccountIdCodec.RequireCanonical("not-an-account", "authority"));
        Assert.Equal("authority", refused.ParamName);
        Assert.IsType<AccountAddressException>(refused.InnerException);
        Assert.StartsWith("Account id must be a canonical I105 account id.", refused.Message, StringComparison.Ordinal);
    }
}
