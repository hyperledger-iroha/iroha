namespace Hyperledger.Iroha.Transactions;

public sealed record class PipelineSubmitOptions
{
    public static PipelineSubmitOptions Default { get; } = new();

    public TimeSpan PollInterval { get; init; } = TimeSpan.FromSeconds(1);

    public TimeSpan Timeout { get; init; } = TimeSpan.FromSeconds(30);

    /// <summary>
    /// The clock that measures <see cref="PollInterval"/> and <see cref="Timeout"/>. Tests inject a
    /// virtual clock so that a wait's outcome does not depend on wall-clock load.
    /// </summary>
    internal TimeProvider TimeProvider { get; init; } = TimeProvider.System;
}
