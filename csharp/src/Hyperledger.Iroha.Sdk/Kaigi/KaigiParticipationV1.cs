namespace Hyperledger.Iroha.Kaigi;

/// <summary>
/// An account's own standing in one call, read from one committed state.
/// <c>ToriiClient.GetKaigiCallParticipationAsync</c> returns it for the account that signs the read. When
/// <see cref="KaigiStaleStateV1"/> recognizes a rejection, read it again and build a new instruction.
/// </summary>
public sealed class KaigiParticipationV1
{
    private readonly NetworkId networkId;
    private readonly byte[] response;
    private readonly KaigiCallInstanceV1? instance;

    /// <summary>Accept only the standing of the requested account in the requested call.</summary>
    internal KaigiParticipationV1(NetworkId networkId, KaigiId callId, string originalAccountId, byte[] response)
    {
        this.networkId = networkId;
        this.response = response;
        var expected = KaigiValidationV1.AccountIdentity(originalAccountId);
        (OriginalAccountId, Status, IsHost, IsActive, AdmissionGranted, Deposit, instance) = KaigiAnswerV1.Read(response, "participation", fields =>
        {
            if (KaigiAnswerV1.CallId(fields) != callId) throw KaigiProofExceptionV1.InvalidStatement("the participation belongs to another call");
            var account = KaigiRecordJsonV1.String(fields["original_account_id"]);
            if (KaigiValidationV1.AccountIdentity(account) != expected)
                throw new KaigiProofExceptionV1(KaigiProofErrorCodeV1.InvalidStatement,
                    $"the call knows this member as {account}; pass it as the original account if it is a former ID of yours",
                    namedAccountId: account);
            return (account, KaigiAnswerV1.Status(fields), KaigiAnswerV1.Flag(fields, "is_host"),
                KaigiAnswerV1.Flag(fields, "active"), KaigiAnswerV1.Flag(fields, "admission_granted"),
                fields.TryGetValue("deposit", out var deposit) ? KaigiDepositV1.Read(deposit) : null,
                KaigiAnswerV1.Instance(networkId, callId, fields));
        });
        CallId = callId;
    }

    /// <summary>Call that this standing belongs to.</summary>
    public KaigiId CallId { get; }
    /// <summary>The account's original identity, which stays the same across rekeys.</summary>
    public string OriginalAccountId { get; }
    /// <summary><c>active</c>, <c>expired</c> or <c>ended</c>.</summary>
    public string Status { get; }
    /// <summary>Whether the account is the host.</summary>
    public bool IsHost { get; }
    /// <summary>Whether the account is the host or joined, and the call is live.</summary>
    public bool IsActive { get; }
    /// <summary>Whether the room policy lets the account try to join now.</summary>
    public bool AdmissionGranted { get; }
    /// <summary>The account's own open deposit in a typed call.</summary>
    public KaigiDepositV1? Deposit { get; }

    /// <summary>
    /// State that join, leave, end and usage of an active private call bind. The ledger names the host only to
    /// its participants, so a first join passes the host from the invitation.
    /// </summary>
    public KaigiCallStateV1 CallState(string? hostId = null) => KaigiCallStateV1.FromParticipation(networkId, response, hostId);

    /// <summary>The run of a typed call that deposits, vouchers and claims name.</summary>
    public KaigiCallInstanceV1 CallInstance() => KaigiAnswerV1.Typed(instance);
}
