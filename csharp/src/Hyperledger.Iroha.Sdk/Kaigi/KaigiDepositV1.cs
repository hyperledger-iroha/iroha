using System.Text.Json;
using Hyperledger.Iroha.Numeric;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>
/// A member's open deposit in a typed call. Vouchers for it name its <see cref="Serial"/>.
/// </summary>
public sealed class KaigiDepositV1
{
    private readonly byte[] voucherPublicKey;

    private KaigiDepositV1(Dictionary<string, JsonElement> fields)
    {
        Serial = KaigiRecordJsonV1.U64(fields["serial"]);
        voucherPublicKey = KaigiAnswerV1.Hex32(fields["voucher_key"]);
        Funded = Quantity(fields["funded"]);
        Paid = Quantity(fields["paid"]);
        ClaimedMs = KaigiRecordJsonV1.U64(fields["claimed_ms"]);
        MeteredMs = KaigiRecordJsonV1.U64(fields["metered_ms"]);
        PresentSinceMs = KaigiRecordJsonV1.OptionalU64(fields["present_since_ms"]);
        DepartedAtMs = KaigiRecordJsonV1.OptionalU64(fields["departed_at_ms"]);
    }

    public ulong Serial { get; }
    /// <summary>Public half of the key that signs this deposit's vouchers.</summary>
    public byte[] VoucherPublicKey => (byte[])voucherPublicKey.Clone();
    /// <summary>Canonical decimal that the member paid in.</summary>
    public string Funded { get; }
    /// <summary>Canonical decimal that the host was paid out.</summary>
    public string Paid { get; }
    /// <summary>Service that the host was paid for.</summary>
    public ulong ClaimedMs { get; }
    /// <summary>Time in the call before the current presence.</summary>
    public ulong MeteredMs { get; }
    /// <summary>Set while the member is in the call.</summary>
    public ulong? PresentSinceMs { get; }
    /// <summary>Set once the member has left.</summary>
    public ulong? DepartedAtMs { get; }

    internal static KaigiDepositV1 Read(JsonElement value) => new(KaigiRecordJsonV1.Object(value,
        "serial", "voucher_key", "funded", "paid", "claimed_ms", "metered_ms", "present_since_ms", "departed_at_ms"));

    private static string Quantity(JsonElement value) => NumericV1.QuantityValue.ParseCanonical(KaigiRecordJsonV1.String(value)).ToString();
}
