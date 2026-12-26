using System.Text.Json;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>Reads a Torii answer about a call, reporting invalid bytes as an invalid statement.</summary>
internal static class KaigiAnswerV1
{
    /// <summary>Read one answer. The label names it in refusals.</summary>
    internal static T Read<T>(ReadOnlyMemory<byte> utf8Json, string label, Func<Dictionary<string, JsonElement>, T> build)
    {
        try
        {
            using var document = JsonDocument.Parse(utf8Json);
            return build(KaigiRecordJsonV1.Object(document.RootElement));
        }
        catch (Exception error) when (error is JsonException or FormatException or ArgumentException or KeyNotFoundException)
        {
            throw KaigiProofExceptionV1.InvalidStatement($"invalid {label}: {error.Message}", error);
        }
    }

    internal static KaigiId CallId(Dictionary<string, JsonElement> fields)
    {
        var call = KaigiRecordJsonV1.String(fields["call_id"]).Split(':', 2);
        return call.Length == 2 ? new KaigiId(call[0], call[1]) : throw KaigiProofExceptionV1.InvalidStatement("the answer has an invalid call_id");
    }

    internal static string Status(Dictionary<string, JsonElement> fields) => KaigiRecordJsonV1.String(fields["status"]) switch
    {
        "active" => "active",
        "expired" => "expired",
        "ended" => "ended",
        _ => throw KaigiProofExceptionV1.InvalidStatement("the answer has an unknown status"),
    };

    internal static bool Flag(Dictionary<string, JsonElement> fields, string name) => fields[name].ValueKind switch
    {
        JsonValueKind.True => true,
        JsonValueKind.False => false,
        _ => throw new JsonException($"{name} must be a boolean"),
    };

    /// <summary>Exactly 64 lower-case hexadecimal digits.</summary>
    internal static byte[] Hex32(JsonElement value)
    {
        var text = KaigiRecordJsonV1.String(value);
        if (text.Length != 64 || text.Any(static digit => digit is not (>= '0' and <= '9' or >= 'a' and <= 'f')))
            throw new FormatException("hashes and keys are 64 lower-case hex digits");
        return Convert.FromHexString(text);
    }

    /// <summary>The run of the call, which only a typed call has.</summary>
    internal static KaigiCallInstanceV1? Instance(NetworkId networkId, KaigiId callId, Dictionary<string, JsonElement> fields) =>
        fields.TryGetValue("instance_hex", out var instance) ? new KaigiCallInstanceV1(networkId, callId, Hex32(instance)) : null;

    /// <summary>Refuse a call without an instance.</summary>
    internal static KaigiCallInstanceV1 Typed(KaigiCallInstanceV1? instance) =>
        instance ?? throw KaigiProofExceptionV1.InvalidStatement("the call is not a typed call");
}
