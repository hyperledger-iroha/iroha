using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;
using Hyperledger.Iroha.Privacy;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>
/// Public values derived from a statement and its private opening. The nullifier is the usage commitment of
/// a usage statement.
/// </summary>
public sealed class KaigiProofOutputsV1 : IEquatable<KaigiProofOutputsV1>
{
    internal const int ByteLength = 96;
    private readonly byte[] preRosterRoot;
    public KaigiProofOutputsV1(KaigiAuthorizationScalarV1 commitment, KaigiAuthorizationScalarV1 nullifier, ReadOnlySpan<byte> preRosterRoot)
    {
        Commitment = commitment ?? throw new ArgumentNullException(nameof(commitment));
        Nullifier = nullifier ?? throw new ArgumentNullException(nameof(nullifier));
        this.preRosterRoot = KaigiValidationV1.Hash(preRosterRoot, nameof(preRosterRoot));
    }
    internal KaigiProofOutputsV1(ReadOnlySpan<byte> outputs)
        : this(new KaigiAuthorizationScalarV1(outputs[..32]), new KaigiAuthorizationScalarV1(outputs[32..64]), outputs[64..ByteLength]) { }
    public KaigiAuthorizationScalarV1 Commitment { get; }
    public KaigiAuthorizationScalarV1 Nullifier { get; }
    /// <summary>Pre-state digest: a participation digest for join and leave, the empty roster root for create, else the authorization root.</summary>
    public byte[] PreRosterRoot => (byte[])preRosterRoot.Clone();
    internal byte[] ToBytes() => [.. Commitment.Bytes, .. Nullifier.Bytes, .. preRosterRoot];
    public bool Equals(KaigiProofOutputsV1? other) => other is not null && ToBytes().AsSpan().SequenceEqual(other.ToBytes());
    public override bool Equals(object? obj) => obj is KaigiProofOutputsV1 other && Equals(other);
    public override int GetHashCode() => HashCode.Combine(Commitment, Nullifier);
}

/// <summary>The public outputs of a statement and its canonical proof envelope.</summary>
public sealed class KaigiProofArtifactsV1
{
    private readonly byte[] proof;
    public KaigiProofArtifactsV1(KaigiProofOutputsV1 outputs, ReadOnlySpan<byte> proof)
    {
        Outputs = outputs ?? throw new ArgumentNullException(nameof(outputs));
        this.proof = KaigiValidationV1.Proof(proof);
    }
    public KaigiProofOutputsV1 Outputs { get; }
    /// <summary>Canonical Norito <c>OpenVerifyEnvelope</c>.</summary>
    public byte[] Proof => (byte[])proof.Clone();
    internal byte[] ToBytes() => [.. Outputs.ToBytes(), .. proof];
    internal KaigiAuthorizationArtifactsV1 ToAuthorization() => new(new(Outputs.Commitment), new(Outputs.Nullifier), Outputs.PreRosterRoot, proof);
    internal KaigiUsageArtifactsV1 ToUsage() => new(Outputs.Nullifier, proof);
}

/// <summary>Derivation, proving and verification of private Kaigi statements in the native bridge.</summary>
public static class KaigiProofsV1
{
    /// <summary>Authorization and usage key hashes of this build.</summary>
    public static (byte[] Authorization, byte[] Usage) VerifyingKeyHashes()
    {
        var hashes = KaigiProofNativeV1.VerifyingKeyHashes();
        return (hashes[..32], hashes[32..]);
    }

    /// <summary>Derive the commitment, nullifier and pre-state digest without proving.</summary>
    public static KaigiProofOutputsV1 Derive(KaigiStatementV1 statement, KaigiBlindingV1 blinding)
    {
        ArgumentNullException.ThrowIfNull(statement);
        ArgumentNullException.ThrowIfNull(blinding);
        return new(blinding.Borrow(secret => KaigiProofNativeV1.Derive(statement.FrameBytes, secret)));
    }

    /// <summary>Prove a statement. The proof has passed local verification when this returns.</summary>
    public static KaigiProofArtifactsV1 Prove(KaigiStatementV1 statement, KaigiBlindingV1 blinding)
    {
        ArgumentNullException.ThrowIfNull(statement);
        ArgumentNullException.ThrowIfNull(blinding);
        var artifacts = blinding.Borrow(secret => KaigiProofNativeV1.Prove(statement.FrameBytes, secret));
        return new(new KaigiProofOutputsV1(artifacts), artifacts.AsSpan(KaigiProofOutputsV1.ByteLength));
    }

    /// <summary>Verify artifacts under the key hash that the network's certified ZK policy pins.</summary>
    /// <exception cref="KaigiProofExceptionV1">The proof does not establish exactly this statement.</exception>
    public static void Verify(KaigiStatementV1 statement, KaigiProofArtifactsV1 artifacts, ReadOnlySpan<byte> verifyingKeyHash)
    {
        ArgumentNullException.ThrowIfNull(statement);
        ArgumentNullException.ThrowIfNull(artifacts);
        KaigiProofNativeV1.Verify(statement.FrameBytes, artifacts.ToBytes(), verifyingKeyHash.ToArray());
    }
}

/// <summary>
/// One builder per private action. Each proves the action from certified call state, verifies the proof
/// locally and returns the finished instruction. When the ledger rejects an instruction with a
/// <see cref="KaigiStaleStateV1"/>, read the state again and build a new one.
/// </summary>
public static class KaigiPrivateCallsV1
{
    /// <summary>Create a private call hosted by <paramref name="hostId"/>.</summary>
    public static CreateKaigiInstruction Create(NetworkId networkId, KaigiId callId, string hostId, KaigiBlindingV1 blinding,
        string? title = null, string? description = null, uint? maxParticipants = null, ulong gasRatePerMinute = 0,
        IReadOnlyDictionary<string, JsonNode?>? metadata = null, ulong? scheduledStartMs = null,
        KaigiRoomPolicy roomPolicy = KaigiRoomPolicy.Authenticated, KaigiRelayManifest? relayManifest = null)
    {
        var call = new NewKaigi(callId, hostId, title, description, maxParticipants, gasRatePerMinute, metadata, scheduledStartMs,
            billingAccount: null, KaigiPrivacyMode.ZkRosterV1, roomPolicy, relayManifest);
        return new(call, KaigiProofsV1.Prove(KaigiStatementV1.HostCreate(networkId, callId, hostId), blinding).ToAuthorization());
    }

    /// <summary>Join the call. The participant is the signing account, by default the subject.</summary>
    public static JoinKaigiInstruction Join(KaigiCallStateV1 state, KaigiBlindingV1 blinding, string? participant = null)
    {
        var proven = KaigiProofsV1.Prove(KaigiStatementV1.Join(state), blinding);
        return new(state.CallId, participant ?? state.SubjectId, proven.ToAuthorization());
    }

    /// <summary>
    /// Leave the call with the opening that joined it. The participant is the signing account, by default the
    /// subject. After a rekey it is the successor account.
    /// </summary>
    public static LeaveKaigiInstruction Leave(KaigiCallStateV1 state, KaigiBlindingV1 blinding, string? participant = null)
    {
        var proven = KaigiProofsV1.Prove(KaigiStatementV1.Leave(state), blinding);
        return new(state.CallId, participant ?? state.SubjectId, proven.ToAuthorization());
    }

    /// <summary>End the call as its host, with the opening that created it.</summary>
    public static EndKaigiInstruction End(KaigiCallStateV1 state, KaigiBlindingV1 blinding, ulong? endedAtMs = null)
    {
        var proven = KaigiProofsV1.Prove(KaigiStatementV1.HostEnd(state), blinding);
        return new(state.CallId, endedAtMs, proven.ToAuthorization());
    }

    /// <summary>Record the next usage segment as the host, with the opening that created the call.</summary>
    public static RecordKaigiUsageInstruction RecordUsage(KaigiCallStateV1 state, KaigiBlindingV1 blinding, ulong durationMs, ulong billedGas)
    {
        var proven = KaigiProofsV1.Prove(KaigiStatementV1.Usage(state, durationMs, billedGas), blinding);
        return new(state.CallId, durationMs, billedGas, proven.ToUsage());
    }
}

/// <summary>Kaigi entry points of the native bridge.</summary>
internal static class KaigiProofNativeV1
{
    private const string Library = "connect_norito_bridge";
    private const uint RequiredRevision = 1;
    private const int MaximumResultBytes = 128 * 1024;
    private static readonly string[] RequiredExports =
    [
        "connect_norito_bridge_abi_version", "connect_norito_free",
        "connect_norito_kaigi_proof_revision_v1", "connect_norito_kaigi_blinding_generate_v1",
        "connect_norito_kaigi_verifying_key_hashes_v1", "connect_norito_kaigi_derive_v1",
        "connect_norito_kaigi_prove_v1", "connect_norito_kaigi_verify_v1",
        "connect_norito_kaigi_media_key_id_v1", "connect_norito_kaigi_voucher_key_v1",
        "connect_norito_kaigi_voucher_digest_v1", "connect_norito_kaigi_voucher_sign_v1",
        "connect_norito_kaigi_voucher_verify_v1",
    ];
    private static readonly Lazy<bool> Available = new(DetectAvailable);

    internal static byte[] GenerateBlinding()
    {
        RequireAvailable();
        var blinding = new byte[KaigiBlindingV1.ByteLength];
        var code = GenerateNative(blinding, (nuint)blinding.Length);
        return code == 0 ? blinding : throw new KaigiProofExceptionV1(Code(code), "the native bridge could not sample a blinding");
    }

    internal static byte[] VerifyingKeyHashes() => Call(HashesNative);
    internal static byte[] Derive(byte[] statement, byte[] blinding) => Call((out nint output, out nuint length) =>
        DeriveNative(statement, (nuint)statement.Length, blinding, (nuint)blinding.Length, out output, out length));
    internal static byte[] Prove(byte[] statement, byte[] blinding) => Call((out nint output, out nuint length) =>
        ProveNative(statement, (nuint)statement.Length, blinding, (nuint)blinding.Length, out output, out length));
    internal static void Verify(byte[] statement, byte[] artifacts, byte[] verifyingKeyHash) => Call((out nint output, out nuint length) =>
        VerifyNative(statement, (nuint)statement.Length, artifacts, (nuint)artifacts.Length, verifyingKeyHash, (nuint)verifyingKeyHash.Length, out output, out length));

    internal static byte[] MediaKeyId(byte[] publicKey) => Call((out nint output, out nuint length) =>
        MediaKeyIdNative(publicKey, (nuint)publicKey.Length, out output, out length));
    internal static byte[] VoucherPublicKey(byte[] seed) => Call((out nint output, out nuint length) =>
        VoucherKeyNative(seed, (nuint)seed.Length, out output, out length));
    internal static byte[] VoucherDigest(byte[] body) => Call((out nint output, out nuint length) =>
        VoucherDigestNative(body, (nuint)body.Length, out output, out length));
    internal static byte[] SignVoucher(byte[] body, byte[] seed) => Call((out nint output, out nuint length) =>
        VoucherSignNative(body, (nuint)body.Length, seed, (nuint)seed.Length, out output, out length));
    internal static void VerifyVoucher(byte[] voucher, byte[] voucherPublicKey) => Call((out nint output, out nuint length) =>
        VoucherVerifyNative(voucher, (nuint)voucher.Length, voucherPublicKey, (nuint)voucherPublicKey.Length, out output, out length));

    private delegate int NativeCall(out nint output, out nuint length);

    private static byte[] Call(NativeCall call)
    {
        RequireAvailable();
        nint output = 0;
        try
        {
            var code = call(out output, out var length);
            if (length > MaximumResultBytes || (output == 0 && length != 0))
                throw new KaigiProofExceptionV1(KaigiProofErrorCodeV1.Internal, "the native bridge returned an invalid buffer");
            var bytes = new byte[(int)length];
            if (output != 0) Marshal.Copy(output, bytes, 0, bytes.Length);
            return code == 0 ? bytes : throw new KaigiProofExceptionV1(Code(code), Encoding.UTF8.GetString(bytes));
        }
        finally { if (output != 0) FreeNative(output); }
    }

    private static KaigiProofErrorCodeV1 Code(int code) =>
        Enum.IsDefined((KaigiProofErrorCodeV1)code) ? (KaigiProofErrorCodeV1)code : KaigiProofErrorCodeV1.Internal;

    private static void RequireAvailable()
    {
        if (!Available.Value) throw new KaigiProofExceptionV1(KaigiProofErrorCodeV1.Unavailable, "the loaded native bridge does not support Kaigi V1 calls");
    }

    private static bool DetectAvailable()
    {
        nint handle = 0;
        try
        {
            return NativeLibrary.TryLoad(Library, typeof(KaigiProofNativeV1).Assembly, null, out handle)
                && RequiredExports.All(symbol => NativeLibrary.TryGetExport(handle, symbol, out _))
                && AbiNative() == PrivacyNative.RequiredBridgeAbiVersion && RevisionNative() == RequiredRevision;
        }
        catch (Exception error) when (error is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException) { return false; }
        finally { if (handle != 0) NativeLibrary.Free(handle); }
    }

    [DllImport(Library, EntryPoint = "connect_norito_bridge_abi_version", CallingConvention = CallingConvention.Cdecl)]
    private static extern uint AbiNative();
    [DllImport(Library, EntryPoint = "connect_norito_free", CallingConvention = CallingConvention.Cdecl)]
    private static extern void FreeNative(nint pointer);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_proof_revision_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern uint RevisionNative();
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_blinding_generate_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int GenerateNative([Out] byte[] output, nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_verifying_key_hashes_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int HashesNative(out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_derive_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int DeriveNative(byte[] statement, nuint statementLength, byte[] blinding, nuint blindingLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_prove_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int ProveNative(byte[] statement, nuint statementLength, byte[] blinding, nuint blindingLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_verify_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int VerifyNative(byte[] statement, nuint statementLength, byte[] artifacts, nuint artifactsLength, byte[] verifyingKeyHash, nuint verifyingKeyHashLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_media_key_id_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int MediaKeyIdNative(byte[] publicKey, nuint publicKeyLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_voucher_key_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int VoucherKeyNative(byte[] seed, nuint seedLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_voucher_digest_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int VoucherDigestNative(byte[] body, nuint bodyLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_voucher_sign_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int VoucherSignNative(byte[] body, nuint bodyLength, byte[] seed, nuint seedLength, out nint output, out nuint length);
    [DllImport(Library, EntryPoint = "connect_norito_kaigi_voucher_verify_v1", CallingConvention = CallingConvention.Cdecl)]
    private static extern int VoucherVerifyNative(byte[] voucher, nuint voucherLength, byte[] voucherPublicKey, nuint voucherPublicKeyLength, out nint output, out nuint length);
}
