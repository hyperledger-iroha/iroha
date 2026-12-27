using System.Globalization;
using System.Text.Json;
using Hyperledger.Iroha;
using Hyperledger.Iroha.Address;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>Account-address behaviour checked against the Rust owner and its generated vectors.</summary>
public sealed class AccountAddressRustParityTests
{
    [Fact]
    public void EveryRustAccountCurveIsDefined()
    {
        using var vectors = LoadCommitmentVectors();
        var algorithms = vectors.RootElement.GetProperty("algorithms").EnumerateArray().ToArray();
        Assert.Equal(13, algorithms.Length);
        foreach (var algorithm in algorithms)
        {
            var curveId = algorithm.GetProperty("curve_id").GetByte();
            Assert.True(Enum.IsDefined(typeof(CurveId), curveId), $"curve {curveId} is not defined");
        }

        Assert.Equal(16, (byte)CurveId.MlDsa87);
        Assert.Equal(17, (byte)CurveId.AigisSig2Sm3);
    }

    [Fact]
    public void MlDsa87AccountRoundTripsWithItsAlgorithmName()
    {
        var publicKey = VectorPublicKey("V4");
        var address = AccountAddress.FromPublicKey(publicKey, CurveId.MlDsa87);

        Assert.Equal(CurveId.MlDsa87, address.CurveIdentifier);
        Assert.Equal("ml-dsa-87", AccountIdCommitment.AlgorithmName(address.CurveIdentifier!.Value));
        Assert.Equal(VectorId("V4"), address);
        var literal = address.ToI105();
        Assert.Equal(address, AccountAddress.Parse(literal));
    }

    [Fact]
    public void HeaderExtensionFlagHasItsOwnErrorCode()
    {
        var canonical = new byte[36];
        canonical[0] = 0x03;
        canonical[2] = 0x01;
        canonical[3] = 0x20;
        canonical[4] = 0x01;

        var exception = Assert.Throws<AccountAddressException>(() => AccountAddress.FromCanonicalBytes(canonical));

        Assert.Equal(AccountAddressErrorCode.UnexpectedExtensionFlag, exception.Code);
    }

    [Theory]
    [InlineData(5)]
    [InlineData(42)]
    [InlineData(421)]
    [InlineData(4242)]
    public void NumericSentinelIsReadWhenThePayloadStartsWithADigit(int discriminant)
    {
        // A protocol ID's payload always starts with the digit symbol `2` (section 2.4).
        var address = VectorId("V7");
        var literal = address.ToI105((ushort)discriminant);
        var sentinel = $"n{discriminant}";
        Assert.StartsWith(sentinel, literal, StringComparison.Ordinal);
        Assert.True(char.IsAsciiDigit(literal[sentinel.Length]), "fixture payload must start with a digit symbol");

        Assert.Equal(address, AccountAddress.Parse(literal));
        Assert.Equal(address, AccountAddress.Parse(literal, (ushort)discriminant));

        // The chain a greedy reading of the sentinel digits would report.
        var greedy = ushort.Parse(literal.AsSpan(1, sentinel.Length), NumberStyles.None, CultureInfo.InvariantCulture);
        var exception = Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(literal, greedy));
        Assert.Equal(AccountAddressErrorCode.UnexpectedNetworkPrefix, exception.Code);
        Assert.EndsWith($"found {discriminant}", exception.Message, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("n05")]
    [InlineData("n0")]
    [InlineData("n753")]
    [InlineData("n369")]
    [InlineData("n65536")]
    [InlineData("n123456")]
    public void SentinelThatIsNotCanonicalIsRefused(string sentinel)
    {
        var address = VectorId("V2");
        var literal = sentinel + address.ToI105(5)[2..];

        Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(literal));
    }

    private static JsonDocument LoadCommitmentVectors()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, "Cargo.toml"))) directory = directory.Parent;
        Assert.NotNull(directory);
        return JsonDocument.Parse(File.ReadAllBytes(
            Path.Combine(directory.FullName, "fixtures/account/id_commitment_vectors.json")));
    }

    private static AccountAddress VectorId(string caseId)
    {
        using var vectors = LoadCommitmentVectors();
        var vector = vectors.RootElement.GetProperty("positive").EnumerateArray()
            .Single(entry => entry.GetProperty("case_id").GetString() == caseId);
        return AccountAddress.FromCanonicalHex(vector.GetProperty("canonical_hex").GetString()!);
    }

    private static byte[] VectorPublicKey(string caseId)
    {
        using var vectors = LoadCommitmentVectors();
        var vector = vectors.RootElement.GetProperty("positive").EnumerateArray()
            .Single(entry => entry.GetProperty("case_id").GetString() == caseId);
        return Convert.FromHexString(vector.GetProperty("controller").GetProperty("public_key_hex").GetString()!);
    }
}
