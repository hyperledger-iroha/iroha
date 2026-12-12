using System.Security.Cryptography;
using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// Pins the account-id bytes the transaction codec writes for the fixture accounts. The digests
/// were captured from the codec before <c>AccountIdCodec</c> owned the account-id wire form, so
/// they show that moving the encoder and decoder changed no byte. The account-id cutover
/// (<c>specs/account_id_commitment.md</c>) changes these bytes and replaces the pins.
/// </summary>
public sealed class AccountIdWirePinTests
{
    private static readonly byte[] NetworkIdBytes = Enumerable.Range(1, 32).Select(static value => (byte)value).ToArray();

    // Per account: SHA-256 of the account id alone, then of a transaction payload whose authority
    // it is.
    private static readonly IReadOnlyDictionary<string, string> CompactPins = new SortedDictionary<string, string>(StringComparer.Ordinal)
    {
        ["V1"] =
            "0c0c17c0d010c5e8c58f160ab4b4f475668945f40f934e0468cb985c1c3318b3 c02ffbd3fc16bfba2a8ab33a780677f4ea78e973dc29d85f939b4f2e8a721c1f",
        ["V10"] =
            "df3426e523d0a001c41dd067f36ef4445ef3fe05a43887f4e8e40e9ad82e056a e80282dd30ae573b6ef3306987b90fbd4dedd4c4c08c924eaf9ae3a31af116c5",
        ["V2"] =
            "25253c7aab3614f0dccba739b75414c9a8691fc1a6849b0854b320c15ed93508 45de064e07779e56d2d94c1ff48cb53f8404cda29bc2397eaafab23556ece241",
        ["V3"] =
            "38862527d650d2859a6214df0bfb8f352ae2cc33f2127fa348375a350858d817 b43baf6d4349b57ce066ce17c0d47796352e064275e858982c0d411936d29f97",
        ["V4"] =
            "d15eacb2c6cfa6713b5464933356df4bb36c03f332681f23698a384e21bb59e1 790da11d5d35824acbea69307be8d36f4ded45dcd4d6d3c9efe4fd38a70668c5",
        ["V9"] =
            "df98338834d02cd2d644c68b78b680850644341469f6ce3851a06d271915dae4 30d9354f9d20447e49d0f41f6e1cb70b746b1fd047df17b7cba9b49b25c918ab",
        ["addr-multisig-council-threshold3"] =
            "50fd03fcce15910ccf6d75b0f2ad75be58d34a49cb84f4042726e3d374758ec2 8a3670b620f40e1e8581ed73c2a15f0d5c2d54f1127a723992502ff23319b3c1",
        ["addr-multisig-default-quorum3"] =
            "96ba1bc2c6557efbd9db816028c663071ef5ab464c304be04912fbcfb15ee851 14073b109f3d09aecb77a9c8129e63d2fa25fd13638d9db506264c5a0c439922",
        ["addr-multisig-wonderland-threshold2"] =
            "55e33883c283c5eb59ffcf814b9272c3afd9148467277f20d5bbbab192ad870b 8984a64a474f8d33d7a7b4a6f0c53d77c22dc572e6f58fb4544d58e5471c43fb",
        ["addr-single-default-ed25519"] =
            "82dfcc376ad8ac1a7425be7f367509b0f1e75553aa97a4a345d0687597256d43 30b74f96c0f201502efd27f621f3b53bc2e5c71cecce23918018634087392af7",
        ["addr-single-treasury-ed25519"] =
            "834ed327c64b451341229b7438d5c8788355ad484ee220695e11b0949538a34c 9542a1278c9387a0d4d41c2b74c53d27b1e50fed4a9570099aa417720eb26827",
    };

    private static readonly IReadOnlyDictionary<string, string> DensePins = new SortedDictionary<string, string>(StringComparer.Ordinal)
    {
        ["V1"] =
            "202fe605426e5cb97179eaf9740f0711d4f7641bc32f8e0d77cc2ae8f1e92b89 d62fbf779c529d64fb88357b67722ddca6b66d62a1d4f10bfa7d88ef49e67191",
        ["V10"] =
            "7c567c1946c4b53ae9615b6608f7d53f11147d88c91f2dd959ab1e8534db531e 93ccd4cc2e6318ab85afea09ceb13f91ca188414bf166b26a2075c43156120e7",
        ["V2"] =
            "a5a7b78ead401205e1dda1ac809ef479f97e939d9373cdd47561d508575cd9e4 0831a62a921e753039a8a522283a379fffdfb2fe9df7e11306262341d982f96c",
        ["V3"] =
            "cdb6d3301b124f809dccf85f6e448ec7a404de609bb00f4d938f07aa18d1946d 64c5fba18471297ef1690cb0d7856081df224199e6b92596d88943f27479c3e4",
        ["V4"] =
            "037da30e88880eaf9822ba97c863694d532ba835962aa91cf87343a0141928fb 7abd3e18253c8ebcdd463670de67c8ba9aff414fc23e96378970c518ee410b49",
        ["V9"] =
            "0b66f796f1e0565877ce87732e2df854dbef04684bde2332e5a1977c4a3e3443 8e21b934b02cb8c2a5f96131a76427c66414c7e3a33792e0a624b81a706847dd",
        ["addr-multisig-council-threshold3"] =
            "d92989813597a1791abd6ae55af2f1ed9dc76f579c7fdf90dc739947fffa8ca8 e1ce4fca2541db757d77b605184617bd665ea345d2a9180c106dcbd4b278a5da",
        ["addr-multisig-default-quorum3"] =
            "33ce95a58dd6e3af3758d9bce15440c7149380598b693922c37db2629caf3616 a6afb20102a6dd90bf01a7e0dcf70ea55034bd945618232996d4e51aafa2883b",
        ["addr-multisig-wonderland-threshold2"] =
            "e67a313fdc3cdf8bc39a4b8946b18cc953f39dad346f6b822022b5b458ca6cb8 4e5079a89f5565374b94d299b18b34c7bf205e7690e49612b783601f178b83df",
        ["addr-single-default-ed25519"] =
            "0ca9fe6ae12e4ba088946876e06ade8a3d34748aca081431d3a6ce223563ff47 454bf678749c389292f78d9cd88880fa8ddc70dac9e6b992739d99ca9417e490",
        ["addr-single-treasury-ed25519"] =
            "b1d8448fc287ed73d042e45f3dcdee1b2363b76faefa255d32afff86a9fd17c4 45645a50151b08d7ac4e16d9a2a460017b5d99b94b420ed8f7d71d312adbc109",
    };

    [Theory]
    [InlineData(NoritoWireLayout.Compact)]
    [InlineData(NoritoWireLayout.Dense)]
    public void AccountIdBytesAreThePinnedBytes(NoritoWireLayout layout)
    {
        var actual = Digests(layout);
        var expected = layout == NoritoWireLayout.Compact ? CompactPins : DensePins;
        Assert.Equal(expected.Count, actual.Count);
        foreach (var (name, digests) in expected)
        {
            Assert.True(actual.TryGetValue(name, out var found), name);
            Assert.Equal(digests, found);
        }
    }

    internal static SortedDictionary<string, string> Digests(NoritoWireLayout layout)
    {
        var digests = new SortedDictionary<string, string>(StringComparer.Ordinal);
        foreach (var (name, literal) in Accounts())
        {
            var context = new TransactionEncodingContext(literal, layout);
            var accountId = context.EncodeAccountController(literal);
            var payload = TransactionWireCodec.EncodePayload(new WireTransactionPayload(
                layout,
                NetworkIdBytes,
                context.ToWireController(literal),
                1_000,
                new WireInstructionsExecutable([]),
                100_000,
                7,
                new WireAuthorityFeePayment([], null),
                []));
            var decoded = TransactionWireCodec.DecodePayload(payload, layout, "payload");
            Assert.Equal(payload, TransactionWireCodec.EncodePayload(decoded));
            digests[name] = $"{Sha256Hex(accountId)} {Sha256Hex(payload)}";
        }

        return digests;
    }

    // The positive address vectors plus the single-key accounts of the commitment vectors, whose
    // keys cover ML-DSA-65, ML-DSA-87 and SM2 identifiers on both sides of the extended-length
    // boundary.
    internal static IEnumerable<(string Name, string Literal)> Accounts()
    {
        using (var addresses = JsonDocument.Parse(File.ReadAllText(Fixture("address_vectors.json"))))
        {
            foreach (var entry in addresses.RootElement.GetProperty("cases").GetProperty("positive").EnumerateArray())
            {
                var hex = entry.GetProperty("encodings").GetProperty("canonical_hex").GetString()!;
                var account = AccountAddress.FromCanonicalBytes(Convert.FromHexString(hex[2..]));
                yield return (entry.GetProperty("case_id").GetString()!, account.ToI105());
            }
        }

        using var commitments = JsonDocument.Parse(File.ReadAllText(Fixture("id_commitment_vectors.json")));
        foreach (var entry in commitments.RootElement.GetProperty("positive").EnumerateArray())
        {
            if (!entry.TryGetProperty("controller", out var controller)
                || controller.GetProperty("kind").GetString() != "single")
            {
                continue;
            }

            var account = AccountAddress.FromPublicKey(
                Convert.FromHexString(controller.GetProperty("public_key_hex").GetString()!),
                (CurveId)controller.GetProperty("curve_id").GetByte());
            yield return (entry.GetProperty("case_id").GetString()!, account.ToI105());
        }
    }

    internal static string Fixture(string name) => Path.Combine(AppContext.BaseDirectory, "Fixtures", name);

    private static string Sha256Hex(byte[] value) => Convert.ToHexStringLower(SHA256.HashData(value));
}
