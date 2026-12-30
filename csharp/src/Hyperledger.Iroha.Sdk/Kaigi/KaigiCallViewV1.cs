using System.Text.Json;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>One call as the ledger shows it to everyone. <c>ToriiClient.GetKaigiCallAsync</c> returns it.</summary>
public sealed class KaigiCallViewV1
{
    private readonly KaigiCallInstanceV1? instance;

    /// <summary>Accept only the view of the requested call.</summary>
    internal KaigiCallViewV1(NetworkId networkId, KaigiId callId, byte[] response)
    {
        (Status, Tariff, instance) = KaigiAnswerV1.Read(response, "call", fields =>
        {
            if (KaigiAnswerV1.CallId(fields) != callId) throw KaigiProofExceptionV1.InvalidStatement("the answer describes another call");
            return (KaigiAnswerV1.Status(fields), fields.TryGetValue("tariff", out var tariff) ? ReadTariff(tariff) : null,
                KaigiAnswerV1.Instance(networkId, callId, fields));
        });
        CallId = callId;
    }

    /// <summary>Call that this view describes.</summary>
    public KaigiId CallId { get; }
    /// <summary><c>active</c>, <c>expired</c> or <c>ended</c>.</summary>
    public string Status { get; }
    /// <summary>
    /// What a member agrees to pay in a typed call, once the host has set it. Show it to the person before
    /// <see cref="KaigiSessionCallsV1.FundUsage"/>.
    /// </summary>
    public KaigiTariffV1? Tariff { get; }

    /// <summary>The run of a typed call that deposits, vouchers and claims name.</summary>
    public KaigiCallInstanceV1 CallInstance() => KaigiAnswerV1.Typed(instance);

    private static KaigiTariffV1 ReadTariff(JsonElement value)
    {
        var fields = KaigiRecordJsonV1.Object(value, "asset", "price_per_minute", "claim_window_ms");
        return new KaigiTariffV1(KaigiRecordJsonV1.String(fields["asset"]), KaigiRecordJsonV1.String(fields["price_per_minute"]),
            KaigiRecordJsonV1.U64(fields["claim_window_ms"]));
    }
}
