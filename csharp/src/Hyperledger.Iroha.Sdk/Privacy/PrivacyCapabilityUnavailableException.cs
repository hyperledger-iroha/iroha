namespace Hyperledger.Iroha.Privacy;

/// <summary>Exact typed reason why the selected committed protocol is unavailable.</summary>
public sealed class PrivacyCapabilityUnavailableException : InvalidOperationException
{
    public PrivacyProtocolIdV1 ProtocolId { get; }
    public PrivacyCapabilityUnavailableReasonV1? Reason { get; }
    public PrivacyCompiledProfileUnavailableReasonV1? CompiledProfileReason { get; }
    public PrivacyCompiledStatementSchemaErrorV1? SchemaError { get; }
    internal PrivacyCapabilityUnavailableException(PrivacyExact12CapabilityRowV1 row)
        : base($"Exact12 protocol {row.ProtocolId.CanonicalLabel()} is unavailable: {row.UnavailableReason}; {row.CompiledProfileUnavailableReason}; {row.CompiledStatementSchemaError}.")
    { ProtocolId = row.ProtocolId; Reason = row.UnavailableReason; CompiledProfileReason = row.CompiledProfileUnavailableReason; SchemaError = row.CompiledStatementSchemaError; }
}
