using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary><c>AccountIdCodec</c>, the owner of the account-id wire form and of reads out of an id.</summary>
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
            var encoded = AccountIdCodec.Encode(layout, AccountIdCodec.ToWireController(account));
            Assert.Equal(new TransactionEncodingContext(literal, layout).EncodeAccountController(literal), encoded);

            var decoded = AccountIdCodec.Decode(encoded, "AccountId", "account", layout);
            Assert.Equal(encoded, AccountIdCodec.Encode(layout, decoded));
            Assert.Equal(account.GetMultisigPolicy() is null, decoded is WireSingleKeyController);

            var trailing = Assert.Throws<ArgumentException>(
                () => AccountIdCodec.Decode([.. encoded, 0], "AccountId", "account", layout));
            Assert.Equal("account", trailing.ParamName);
        }
    }

    [Fact]
    public void UnknownControllerDiscriminantIsRefused()
    {
        byte[] taggedKey = [0, .. Enumerable.Repeat((byte)0xA1, 32)];
        var writer = new CanonicalNoritoWriter(NoritoWireLayout.Compact);
        writer.WriteEnumTag(2);
        writer.WriteField(TransactionWireCodec.EncodeConstVec(NoritoWireLayout.Compact, taggedKey));
        var refused = Assert.Throws<ArgumentException>(
            () => AccountIdCodec.Decode(writer.ToArray(), "AccountId", "account", NoritoWireLayout.Compact));
        Assert.Contains("unknown discriminant 2", refused.Message, StringComparison.Ordinal);

        var single = new CanonicalNoritoWriter(NoritoWireLayout.Compact);
        single.WriteEnumTag(0);
        single.WriteField(TransactionWireCodec.EncodeConstVec(NoritoWireLayout.Compact, taggedKey));
        Assert.Equal(
            single.ToArray(),
            AccountIdCodec.Encode(NoritoWireLayout.Compact, new WireSingleKeyController(taggedKey)));
    }

    [Fact]
    public void ReadsOutOfAnIdComeFromTheOwner()
    {
        var single = AccountIdWirePinTests.Accounts().First(static account => account.Name == "V1");
        var account = AccountIdCodec.Parse(single.Literal);
        var key = account.PublicKey;
        Assert.True(AccountIdCodec.IsSingleKey(account, CurveId.Ed25519, key));
        Assert.False(AccountIdCodec.IsSingleKey(account, CurveId.Secp256k1, key));
        key[0] ^= 1;
        Assert.False(AccountIdCodec.IsSingleKey(account, CurveId.Ed25519, key));

        var multisig = AccountIdWirePinTests.Accounts().First(static account => account.Name.StartsWith("addr-multisig", StringComparison.Ordinal));
        var policyAccount = AccountIdCodec.Parse(multisig.Literal);
        Assert.False(AccountIdCodec.IsSingleKey(policyAccount, CurveId.Ed25519, key));
        Assert.IsType<WireMultisigController>(AccountIdCodec.ToWireController(policyAccount));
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
