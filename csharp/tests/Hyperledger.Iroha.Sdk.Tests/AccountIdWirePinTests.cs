using System.Buffers.Binary;
using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// Pins the account-id bytes the transaction codec writes to the layout of
/// <c>specs/account_id_commitment.md</c> section 2.3: the Norito <c>AccountId</c> is a byte string
/// of the 50 ID bytes, its count then the raw bytes, in every layout. The accounts are every
/// positive vector of <c>fixtures/account/id_commitment_vectors.json</c> (single-key, multisig and
/// protocol IDs).
/// </summary>
public sealed class AccountIdWirePinTests
{
    private static readonly byte[] NetworkIdBytes = Enumerable.Range(1, 32).Select(static value => (byte)value).ToArray();

    [Theory]
    [InlineData(NoritoWireLayout.Compact)]
    [InlineData(NoritoWireLayout.Dense)]
    public void AccountIdBytesAreTheIdByteString(NoritoWireLayout layout)
    {
        var count = 0;
        foreach (var (_, literal) in Accounts())
        {
            var id = AccountAddress.Parse(literal).CanonicalBytes();
            Assert.Equal(AccountAddress.IdLength, id.Length);

            // Compact: the u64 little-endian count 50, then the ID bytes. Dense: the varint count
            // 0x32, then the ID bytes.
            byte[] expected = layout == NoritoWireLayout.Compact
                ? [.. LittleEndianCount(AccountAddress.IdLength), .. id]
                : [(byte)AccountAddress.IdLength, .. id];
            var context = new TransactionEncodingContext(literal, layout);
            Assert.Equal(expected, context.EncodeAccountId(literal));

            // The payload's authority field is that byte string, and the payload round-trips.
            var payload = TransactionWireCodec.EncodePayload(new WireTransactionPayload(
                layout,
                NetworkIdBytes,
                TransactionEncodingContext.ToWireAccountId(literal),
                1_000,
                new WireInstructionsExecutable([]),
                100_000,
                7,
                new WireAuthorityFeePayment([], null),
                []));
            Assert.Equal(expected, TransactionWireCodec.PayloadAuthorityField(payload, "payload", layout).ToArray());
            var decoded = TransactionWireCodec.DecodePayload(payload, layout, "payload");
            Assert.Equal(AccountAddress.Parse(literal), decoded.Authority);
            Assert.Equal(payload, TransactionWireCodec.EncodePayload(decoded));
            count++;
        }

        Assert.Equal(10, count);
    }

    [Fact]
    public void CompactV1AccountIdIsThePinnedFrame()
    {
        // V1 (RFC 8032 TEST 1 key): `32 00 00 00 00 00 00 00` then the 50 ID bytes; as a record
        // field it is prefixed by its compact 58-byte length `3a`.
        const string v1 = "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10";
        var literal = AccountAddress.FromCanonicalHex("0x" + v1).ToI105();
        var encoded = new TransactionEncodingContext(literal).EncodeAccountId(literal);
        Assert.Equal("3200000000000000" + v1, Convert.ToHexStringLower(encoded));
        var field = new CanonicalNoritoWriter(NoritoWireLayout.Compact);
        field.WriteField(encoded);
        Assert.Equal("3a" + "3200000000000000" + v1, Convert.ToHexStringLower(field.ToArray()));
    }

    /// <summary>Every positive commitment vector: its case id and its <c>sora</c> I105 literal.</summary>
    internal static IEnumerable<(string Name, string Literal)> Accounts()
    {
        using var commitments = JsonDocument.Parse(File.ReadAllText(Fixture("id_commitment_vectors.json")));
        var accounts = new List<(string Name, string Literal)>();
        foreach (var entry in commitments.RootElement.GetProperty("positive").EnumerateArray())
        {
            accounts.Add((
                entry.GetProperty("case_id").GetString()!,
                entry.GetProperty("i105").GetProperty("sora").GetString()!));
        }

        return accounts;
    }

    internal static string Fixture(string name) => Path.Combine(AppContext.BaseDirectory, "Fixtures", name);

    private static byte[] LittleEndianCount(int count)
    {
        var bytes = new byte[sizeof(ulong)];
        BinaryPrimitives.WriteUInt64LittleEndian(bytes, (ulong)count);
        return bytes;
    }
}
