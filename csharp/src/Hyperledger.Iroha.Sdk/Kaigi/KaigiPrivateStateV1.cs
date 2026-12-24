using System.Security.Cryptography;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>Stable failure class of a Kaigi operation, shared by every SDK.</summary>
public enum KaigiProofErrorCodeV1
{
    InvalidInput = -701,
    InvalidStatement = -702,
    BlindingMismatch = -703,
    ProofRejected = -704,
    KeyMismatch = -705,
    Unavailable = -706,
    Internal = -707,
}

/// <summary>A refused Kaigi operation. The text never contains a secret.</summary>
public sealed class KaigiProofExceptionV1 : InvalidOperationException
{
    internal KaigiProofExceptionV1(KaigiProofErrorCodeV1 code, string message, Exception? inner = null, string? namedAccountId = null)
        : base(message, inner) => (Code, NamedAccountId) = (code, namedAccountId);
    public KaigiProofErrorCodeV1 Code { get; }
    /// <summary>The account that a participation answer named instead of the requested one, and null for every other refusal.</summary>
    public string? NamedAccountId { get; }
    internal static KaigiProofExceptionV1 InvalidStatement(string message, Exception? inner = null) => new(KaigiProofErrorCodeV1.InvalidStatement, message, inner);
}

/// <summary>
/// Retry signal: the proof was valid, but the call state it binds has changed. Read the call state
/// again and build a new instruction.
/// </summary>
public sealed class KaigiStaleStateV1
{
    private KaigiStaleStateV1(string rejection) => Rejection = rejection;
    /// <summary>An end proof binds a roster root that has changed. A typed call never reports this.</summary>
    public static KaigiStaleStateV1 RosterRoot { get; } = new("roster root differs from authenticated call state");
    /// <summary>A usage proof binds a root or segment that has changed.</summary>
    public static KaigiStaleStateV1 UsageContext { get; } = new("Kaigi usage differs from authenticated call, host, root, segment or billed tuple");
    /// <summary>The stable ledger text of this rejection.</summary>
    public string Rejection { get; }

    /// <summary>The stale state named by a transaction rejection, or null for any other refusal.</summary>
    public static KaigiStaleStateV1? FromRejection(string rejection)
    {
        ArgumentNullException.ThrowIfNull(rejection);
        return rejection.Contains(RosterRoot.Rejection, StringComparison.Ordinal) ? RosterRoot
            : rejection.Contains(UsageContext.Rejection, StringComparison.Ordinal) ? UsageContext : null;
    }

    /// <summary>The stale state named by the message of a submission failure or of one of its causes.</summary>
    public static KaigiStaleStateV1? FromRejection(Exception failure)
    {
        ArgumentNullException.ThrowIfNull(failure);
        for (Exception? cause = failure; cause is not null; cause = cause.InnerException)
            if (FromRejection(cause.Message) is { } stale) return stale;
        return null;
    }
}

/// <summary>A 32-byte Kaigi secret in a buffer that <see cref="Dispose"/> clears. Builders borrow it; the owner disposes it.</summary>
public abstract class KaigiSecretV1 : IDisposable
{
    public const int ByteLength = 32;
    // Pinned, so the collector never leaves an uncleared copy behind.
    private readonly byte[] bytes = GC.AllocateArray<byte>(ByteLength, pinned: true);
    private bool disposed;

    private protected KaigiSecretV1(ReadOnlySpan<byte> secret, string label)
    {
        if (secret.Length != ByteLength)
            throw new KaigiProofExceptionV1(KaigiProofErrorCodeV1.InvalidInput, $"{label} must contain exactly {ByteLength} bytes");
        secret.CopyTo(bytes);
    }
    ~KaigiSecretV1() => CryptographicOperations.ZeroMemory(bytes);

    /// <summary>Return a copy for private storage. The caller clears it after use.</summary>
    public byte[] ExportCopy() => Borrow(static owned => (byte[])owned.Clone());

    internal T Borrow<T>(Func<byte[], T> action)
    {
        lock (bytes)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            try { return action(bytes); }
            finally { GC.KeepAlive(this); }
        }
    }

    public void Dispose()
    {
        lock (bytes) { CryptographicOperations.ZeroMemory(bytes); disposed = true; }
        GC.SuppressFinalize(this);
    }
}

/// <summary>
/// The private opening of one participation. The same opening joins and leaves, or creates, bills and ends a
/// call. Keep its exported bytes under owner-only custody until the participation is over. Native code refuses
/// a value that is not a canonical nonzero field element.
/// </summary>
public sealed class KaigiBlindingV1(ReadOnlySpan<byte> blinding) : KaigiSecretV1(blinding, "blinding")
{
    /// <summary>Sample a new opening from the operating system's random source.</summary>
    public static KaigiBlindingV1 Generate()
    {
        var sampled = KaigiProofNativeV1.GenerateBlinding();
        try { return new KaigiBlindingV1(sampled); }
        finally { CryptographicOperations.ZeroMemory(sampled); }
    }

    public override string ToString() => "KaigiBlindingV1([REDACTED])";
}

/// <summary>
/// Certified state of one account in one private call. The subject is the account's original identity, which
/// stays the same across rekeys. The host's sequence is zero and its commitment is the one stored at
/// creation. A participant has a commitment only while joined.
/// </summary>
public sealed class KaigiCallStateV1
{
    private readonly byte[] authorizationRoot;
    public KaigiCallStateV1(NetworkId networkId, KaigiId callId, string hostId, string subjectId, ulong participationSequence,
        ReadOnlySpan<byte> authorizationRoot, uint segmentIndex, KaigiAuthorizationScalarV1? activeCommitment = null)
    {
        NetworkId = networkId ?? throw new ArgumentNullException(nameof(networkId));
        CallId = callId ?? throw new ArgumentNullException(nameof(callId));
        HostId = TransactionEncodingContext.CanonicalizeAccountId(hostId, nameof(hostId));
        SubjectId = TransactionEncodingContext.CanonicalizeAccountId(subjectId, nameof(subjectId));
        ParticipationSequence = participationSequence;
        this.authorizationRoot = KaigiValidationV1.Hash(authorizationRoot, nameof(authorizationRoot));
        SegmentIndex = segmentIndex;
        ActiveCommitment = activeCommitment;
    }
    public NetworkId NetworkId { get; }
    public KaigiId CallId { get; }
    public string HostId { get; }
    public string SubjectId { get; }
    public ulong ParticipationSequence { get; }
    /// <summary>
    /// Digest that the host's end and usage proofs bind: the current roster root of a baseline call, or the
    /// constant instance hash of a typed call. Torii reports either one as <c>roster_root_hex</c>.
    /// </summary>
    public byte[] AuthorizationRoot => (byte[])authorizationRoot.Clone();
    public uint SegmentIndex { get; }
    public KaigiAuthorizationScalarV1? ActiveCommitment { get; }
    /// <summary>Whether this state belongs to the original host.</summary>
    public bool IsHost => KaigiValidationV1.AccountIdentity(SubjectId) == KaigiValidationV1.AccountIdentity(HostId);

    /// <summary>
    /// Read the <c>/v1/kaigi/calls/{call_id}/participation</c> response of an active private call. The ledger
    /// names the host only to its participants, so a first join passes the host from the invitation.
    /// </summary>
    public static KaigiCallStateV1 FromParticipation(NetworkId networkId, ReadOnlyMemory<byte> utf8Json, string? hostId = null)
    {
        ArgumentNullException.ThrowIfNull(networkId);
        return KaigiAnswerV1.Read(utf8Json, "participation", fields =>
        {
            string Text(string name) => KaigiRecordJsonV1.String(fields[name]);
            if (Text("privacy_mode") != "private" || Text("status") != "active")
                throw KaigiProofExceptionV1.InvalidStatement("private proofs need an active private call");
            var named = fields.ContainsKey("host_account_id") ? Text("host_account_id") : null;
            var host = named ?? hostId ?? throw KaigiProofExceptionV1.InvalidStatement("hostId is required until the account has joined");
            if (hostId is not null && KaigiValidationV1.AccountIdentity(host) != KaigiValidationV1.AccountIdentity(hostId))
                throw KaigiProofExceptionV1.InvalidStatement("hostId differs from the certified host");
            return new KaigiCallStateV1(networkId, KaigiAnswerV1.CallId(fields), host, Text("original_account_id"),
                KaigiRecordJsonV1.U64(fields["sequence"]), KaigiAnswerV1.Hex32(fields["roster_root_hex"]),
                KaigiRecordJsonV1.U32(fields["segments_recorded"]),
                fields.ContainsKey("active_commitment_hex")
                    ? new KaigiAuthorizationScalarV1(KaigiAnswerV1.Hex32(fields["active_commitment_hex"])) : null);
        });
    }

    internal byte[] StoredCommitment(string missing) => ActiveCommitment?.ToLittleEndianBytes() ?? throw KaigiProofExceptionV1.InvalidStatement(missing);
    internal byte[] HostCommitment()
    {
        if (!IsHost) throw KaigiProofExceptionV1.InvalidStatement("only the host ends a call or records its usage");
        return StoredCommitment("host state lacks the commitment stored at creation");
    }
}

/// <summary>The canonical public statement of one private action.</summary>
public sealed class KaigiStatementV1 : IEquatable<KaigiStatementV1>
{
    private const string TypeName = "iroha_core_zk::kaigi_client_v1::KaigiStatementV1";
    private readonly byte[] frame;
    private KaigiStatementV1(NetworkId networkId, KaigiId callId, string hostId, uint tag, Func<TransactionEncodingContext, byte[][]> fields)
    {
        ArgumentNullException.ThrowIfNull(networkId);
        ArgumentNullException.ThrowIfNull(callId);
        var context = new TransactionEncodingContext(hostId);
        frame = NoritoCodec.Encode(TypeName, KaigiWireV1.Struct(networkId.AsSpan().ToArray(), callId.Encode(context), context.EncodeAccountId(hostId),
            [.. context.EncodeUInt32(tag), .. KaigiWireV1.Struct(fields(context))]), NoritoCodec.CanonicalLayoutFlags);
    }
    private KaigiStatementV1(KaigiCallStateV1 state, uint tag, Func<TransactionEncodingContext, byte[][]> fields)
        : this(state.NetworkId, state.CallId, state.HostId, tag, fields) { }

    /// <summary>Canonical Norito frame that proving and verification take.</summary>
    public byte[] Frame => (byte[])frame.Clone();
    internal byte[] FrameBytes => frame;

    /// <summary>State the creation of a call with an empty roster.</summary>
    public static KaigiStatementV1 HostCreate(NetworkId networkId, KaigiId callId, string hostId) => new(networkId, callId, hostId, 0, static _ => []);

    /// <summary>State a join at the next certified participation sequence.</summary>
    public static KaigiStatementV1 Join(KaigiCallStateV1 state)
    {
        ArgumentNullException.ThrowIfNull(state);
        if (state.ActiveCommitment is not null) throw KaigiProofExceptionV1.InvalidStatement("this account already takes part in the call");
        return new(state, 1, context => [context.EncodeAccountId(state.SubjectId), context.EncodeUInt64(state.ParticipationSequence)]);
    }

    /// <summary>State a leave of the current participation.</summary>
    public static KaigiStatementV1 Leave(KaigiCallStateV1 state)
    {
        ArgumentNullException.ThrowIfNull(state);
        var stored = state.StoredCommitment("this account does not take part in the call");
        return new(state, 2, context => [context.EncodeAccountId(state.SubjectId), context.EncodeUInt64(state.ParticipationSequence), stored]);
    }

    /// <summary>State the end of a call by its host.</summary>
    public static KaigiStatementV1 HostEnd(KaigiCallStateV1 state)
    {
        ArgumentNullException.ThrowIfNull(state);
        var stored = state.HostCommitment();
        return new(state, 3, _ => [state.AuthorizationRoot, stored]);
    }

    /// <summary>State the next usage segment recorded by the host.</summary>
    public static KaigiStatementV1 Usage(KaigiCallStateV1 state, ulong durationMs, ulong billedGas)
    {
        ArgumentNullException.ThrowIfNull(state);
        var stored = state.HostCommitment();
        return new(state, 4, context => [state.AuthorizationRoot, context.EncodeUInt32(state.SegmentIndex), context.EncodeUInt64(durationMs), context.EncodeUInt64(billedGas), stored]);
    }

    public bool Equals(KaigiStatementV1? other) => other is not null && frame.AsSpan().SequenceEqual(other.frame);
    public override bool Equals(object? obj) => obj is KaigiStatementV1 other && Equals(other);
    public override int GetHashCode() { var hash = new HashCode(); hash.AddBytes(frame); return hash.ToHashCode(); }
}
