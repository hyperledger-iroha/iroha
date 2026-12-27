using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// The Norito form of the authority witness against the vectors of
/// <c>specs/account_id_commitment.md</c> section 5.2, which Rust pins in
/// <c>iroha_data_model::account::witness::codec_tests</c>.
/// </summary>
public sealed class AuthorityWitnessCodecTests
{
    // RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys.
    private const string Rfc8032Test1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    private const string Rfc8032Test2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
    private const string Rfc8032Test3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";

    // Vector V2's secp256k1 key (`fixtures/account/secp256k1_public_key.hex`).
    private const string V2Secp256k1 = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc";

    public static TheoryData<NoritoWireLayout> TypedLayouts => [NoritoWireLayout.Compact, NoritoWireLayout.Dense];

    [Fact]
    public void SingleKeyPayloadsArePinned()
    {
        // V1: tag 0, field(u32 Ed25519 = 0), field(u64 count 32 then the key): 50 bytes.
        var v1 = new WireSingleKeyWitness(CurveId.Ed25519, Convert.FromHexString(Rfc8032Test1));
        var v1Bytes = AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, v1);
        Assert.Equal("00000000040000000028" + "2000000000000000" + Rfc8032Test1, Convert.ToHexStringLower(v1Bytes));
        Assert.Equal(50, v1Bytes.Length);
        AssertSameWitness(v1, Decode(v1Bytes, NoritoWireLayout.Compact));

        // V2: secp256k1 has wire tag 1 and a 33-byte key.
        var v2 = new WireSingleKeyWitness(CurveId.Secp256k1, Convert.FromHexString(V2Secp256k1));
        Assert.Equal(
            "00000000040100000029" + "2100000000000000" + V2Secp256k1,
            Convert.ToHexStringLower(AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, v2)));
    }

    [Fact]
    public void MultisigPayloadIsPinned()
    {
        // V5: tag 1, then the policy record. A member is field(u32 algorithm) 5 bytes,
        // field(key) 41 and field(u16 weight) 3.
        static string Member(string key) => "31" + "040000000028" + "2000000000000000" + key + "020100";
        var sequence = "0300000000000000" + Member(Rfc8032Test2) + Member(Rfc8032Test1) + Member(Rfc8032Test3);
        Assert.Equal(158, sequence.Length / 2);
        var record = "0101020200" + "9e01" + sequence;
        Assert.Equal(165, record.Length / 2);
        var expected = "01000000" + "a501" + record;

        Assert.Equal(expected, Convert.ToHexStringLower(AuthorityWitnessCodec.Encode(NoritoWireLayout.Compact, V5Witness())));
        AssertSameWitness(V5Witness(), Decode(Convert.FromHexString(expected), NoritoWireLayout.Compact));
    }

    [Theory]
    [MemberData(nameof(TypedLayouts))]
    public void EveryVariantAndAlgorithmRoundTripsWithoutKeyValidation(NoritoWireLayout layout)
    {
        // The decoder validates no key and no policy shape: bytes that are no key, an empty
        // policy and an unknown policy version all round-trip.
        var curves = Enum.GetValues<CurveId>()
            .OrderBy(static curve => AccountIdCodec.PublicKeyWireTag(curve))
            .ToArray();
        Assert.Equal(13, curves.Length);
        var witnesses = curves
            .Select(static (curve, index) => (WireAuthorityWitness)new WireSingleKeyWitness(
                curve, Enumerable.Repeat((byte)index, index * 7).ToArray()))
            .Append(V5Witness())
            .Append(new WireMultisigWitness(
                1,
                3,
                curves.Select(static curve => new WireMultisigWitnessMember(curve, [0xA5, 0xA5, 0xA5], 1)).ToList()))
            .Append(new WireMultisigWitness(0, 0, []));

        foreach (var witness in witnesses)
        {
            var encoded = AuthorityWitnessCodec.Encode(layout, witness);
            var decoded = Decode(encoded, layout);
            AssertSameWitness(witness, decoded);
            Assert.Equal(encoded, AuthorityWitnessCodec.Encode(layout, decoded));
        }
    }

    [Fact]
    public void DecodingChecksTheFramingAndTheAlgorithmTag()
    {
        // Thirty-one bytes are no Ed25519 key, and decoding does not care.
        var valid = AuthorityWitnessCodec.Encode(
            NoritoWireLayout.Compact,
            new WireSingleKeyWitness(CurveId.Ed25519, Enumerable.Repeat((byte)0x11, 31).ToArray()));
        _ = Decode(valid, NoritoWireLayout.Compact);

        // Every algorithm wire tag past the last one is refused (bytes 5..9 are the tag).
        foreach (var tag in new uint[] { 13, 0x7f, 0xff, 0x100, uint.MaxValue })
        {
            var bytes = valid.ToArray();
            BitConverter.TryWriteBytes(bytes.AsSpan(5, 4), tag);
            Assert.Throws<ArgumentException>(() => Decode(bytes, NoritoWireLayout.Compact));
        }

        // A variant tag other than 0 and 1.
        var badVariant = valid.ToArray();
        badVariant[0] = 2;
        Assert.Throws<ArgumentException>(() => Decode(badVariant, NoritoWireLayout.Compact));

        // A key count (bytes 10..18) that disagrees with its field length.
        var badCount = valid.ToArray();
        badCount[10] = 32;
        Assert.Throws<ArgumentException>(() => Decode(badCount, NoritoWireLayout.Compact));

        // Truncated, a trailing byte, and the other layout's bytes.
        Assert.Throws<ArgumentException>(() => Decode(valid[..^1], NoritoWireLayout.Compact));
        Assert.Throws<ArgumentException>(() => Decode([.. valid, 0], NoritoWireLayout.Compact));
        Assert.Throws<ArgumentException>(() => Decode(valid, NoritoWireLayout.Dense));
    }

    [Fact]
    public void AWitnessBindsOnlyTheAccountItBuilds()
    {
        var key = Convert.FromHexString(Rfc8032Test1);
        var single = AccountAddress.FromCanonicalBytes(AccountIdCommitment.SingleKeyId(CurveId.Ed25519, key));
        Assert.True(AuthorityWitnessCodec.Binds(new WireSingleKeyWitness(CurveId.Ed25519, key), single));

        // Another key, another curve, a multisig witness of the same key.
        Assert.False(AuthorityWitnessCodec.Binds(
            new WireSingleKeyWitness(CurveId.Ed25519, Convert.FromHexString(Rfc8032Test2)), single));
        Assert.False(AuthorityWitnessCodec.Binds(new WireSingleKeyWitness(CurveId.Secp256k1, key), single));
        Assert.False(AuthorityWitnessCodec.Binds(
            new WireMultisigWitness(1, 1, [new WireMultisigWitnessMember(CurveId.Ed25519, key, 1)]),
            single));

        var multisig = AccountIdCodec.FromWitness(V5Witness());
        Assert.True(AuthorityWitnessCodec.Binds(V5Witness(), multisig));
        // Another threshold or another weight builds another account; the members in another
        // order are a malformed witness (W3), refused before any commitment is computed.
        var v5 = V5Witness();
        var reordered = Assert.Throws<ArgumentException>(
            () => AuthorityWitnessCodec.Binds(v5 with { Members = v5.Members.Reverse().ToList() }, multisig));
        Assert.Contains("canonical order", reordered.Message, StringComparison.Ordinal);
        Assert.False(AuthorityWitnessCodec.Binds(v5 with { Threshold = 1 }, multisig));
        Assert.False(AuthorityWitnessCodec.Binds(
            v5 with { Members = [v5.Members[0] with { Weight = 2 }, v5.Members[1], v5.Members[2]] },
            multisig));
        Assert.False(AuthorityWitnessCodec.Binds(new WireSingleKeyWitness(CurveId.Ed25519, key), multisig));
    }

    private static WireMultisigWitness V5Witness() => new(
        1,
        2,
        new[] { Rfc8032Test2, Rfc8032Test1, Rfc8032Test3 }
            .Select(static key => new WireMultisigWitnessMember(CurveId.Ed25519, Convert.FromHexString(key), 1))
            .ToList());

    private static WireAuthorityWitness Decode(byte[] bytes, NoritoWireLayout layout) =>
        AuthorityWitnessCodec.Decode(bytes, "witness", "bytes", layout);

    private static void AssertSameWitness(WireAuthorityWitness expected, WireAuthorityWitness actual)
    {
        switch (expected)
        {
            case WireSingleKeyWitness single:
                var decodedSingle = Assert.IsType<WireSingleKeyWitness>(actual);
                Assert.Equal(single.Curve, decodedSingle.Curve);
                Assert.Equal(single.PublicKey, decodedSingle.PublicKey);
                break;
            case WireMultisigWitness multisig:
                var decodedMultisig = Assert.IsType<WireMultisigWitness>(actual);
                Assert.Equal(multisig.Version, decodedMultisig.Version);
                Assert.Equal(multisig.Threshold, decodedMultisig.Threshold);
                Assert.Equal(multisig.Members.Count, decodedMultisig.Members.Count);
                for (var index = 0; index < multisig.Members.Count; index++)
                {
                    Assert.Equal(multisig.Members[index].Curve, decodedMultisig.Members[index].Curve);
                    Assert.Equal(multisig.Members[index].PublicKey, decodedMultisig.Members[index].PublicKey);
                    Assert.Equal(multisig.Members[index].Weight, decodedMultisig.Members[index].Weight);
                }

                break;
            default:
                Assert.Fail("unknown witness");
                break;
        }
    }
}
