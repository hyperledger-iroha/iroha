using System.Numerics;
using System.Security.Cryptography;
using System.Text;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Numeric;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Kaigi;

/// <summary>
/// One run of a typed call. A later call under the same name has another instance, so a deposit or voucher
/// for one run is worth nothing in the next.
/// </summary>
public sealed class KaigiCallInstanceV1 : IEquatable<KaigiCallInstanceV1>
{
    private readonly byte[] instance;
    public KaigiCallInstanceV1(NetworkId networkId, KaigiId callId, ReadOnlySpan<byte> instance)
    {
        NetworkId = networkId ?? throw new ArgumentNullException(nameof(networkId));
        CallId = callId ?? throw new ArgumentNullException(nameof(callId));
        this.instance = KaigiValidationV1.Hash(instance, nameof(instance));
    }
    public NetworkId NetworkId { get; }
    public KaigiId CallId { get; }
    /// <summary>Hash that the ledger gave this run when it was created.</summary>
    public byte[] Instance => (byte[])instance.Clone();
    internal byte[] InstanceBytes => instance;

    public bool Equals(KaigiCallInstanceV1? other) => other is not null && NetworkId.Equals(other.NetworkId)
        && CallId.Equals(other.CallId) && instance.AsSpan().SequenceEqual(other.instance);
    public override bool Equals(object? obj) => obj is KaigiCallInstanceV1 other && Equals(other);
    public override int GetHashCode() => HashCode.Combine(CallId, Convert.ToHexString(instance));
}

/// <summary>
/// Identity of a member's media key: the hash of the complete public key. The media key signs media
/// handshakes off the ledger. Name a fresh key for each call; it is not an account key and can use any
/// signature algorithm.
/// </summary>
public sealed class KaigiMediaKeyIdV1 : IEquatable<KaigiMediaKeyIdV1>
{
    private readonly byte[] hash;
    public KaigiMediaKeyIdV1(ReadOnlySpan<byte> id) => hash = KaigiValidationV1.Hash(id, nameof(id));

    /// <summary>Identify a public key given as its canonical multihash.</summary>
    public static KaigiMediaKeyIdV1 Of(string publicKey)
    {
        ArgumentNullException.ThrowIfNull(publicKey);
        return new(KaigiProofNativeV1.MediaKeyId(Encoding.UTF8.GetBytes(publicKey)));
    }

    /// <summary>Exact 32 bytes of the hash.</summary>
    public byte[] Bytes => (byte[])hash.Clone();
    public bool Equals(KaigiMediaKeyIdV1? other) => other is not null && hash.AsSpan().SequenceEqual(other.hash);
    public override bool Equals(object? obj) => obj is KaigiMediaKeyIdV1 other && Equals(other);
    public override int GetHashCode() => Convert.ToHexString(hash).GetHashCode(StringComparison.Ordinal);
}

/// <summary>
/// What the host charges for a call. Members agree to it one by one, when a deposit repeats it. The claim
/// window is the time the host has to claim after a member leaves or the call closes.
/// </summary>
public sealed record KaigiTariffV1
{
    /// <summary>Shortest claim window, 10 minutes.</summary>
    public const ulong ClaimWindowMinMs = 600_000;
    /// <summary>Longest claim window, 24 hours.</summary>
    public const ulong ClaimWindowMaxMs = 86_400_000;

    private readonly NumericV1.QuantityValue price;
    public KaigiTariffV1(string assetDefinitionId, string pricePerMinute, ulong claimWindowMs)
    {
        AssetDefinitionId = TransactionEncodingContext.CanonicalizeAssetDefinitionId(assetDefinitionId, nameof(assetDefinitionId));
        price = NumericV1.QuantityValue.ParseCanonical(pricePerMinute);
        if (price.Mantissa.IsZero) throw KaigiProofExceptionV1.InvalidStatement("the price per minute must be positive");
        if (claimWindowMs is < ClaimWindowMinMs or > ClaimWindowMaxMs)
            throw KaigiProofExceptionV1.InvalidStatement($"the claim window must be {ClaimWindowMinMs} to {ClaimWindowMaxMs} ms");
        ClaimWindowMs = claimWindowMs;
    }
    /// <summary>Canonical Base58 asset definition ID.</summary>
    public string AssetDefinitionId { get; }
    /// <summary>Price per minute as a canonical decimal.</summary>
    public string PricePerMinute => price.ToString();
    public ulong ClaimWindowMs { get; }

    internal bool CoversOneMinute(NumericV1.QuantityValue quantity) =>
        quantity.Mantissa * BigInteger.Pow(10, price.Scale) >= price.Mantissa * BigInteger.Pow(10, quantity.Scale);
    internal byte[] Encode(TransactionEncodingContext context) => KaigiWireV1.Struct(
        context.EncodeAssetDefinitionId(AssetDefinitionId), context.EncodeQuantity(price), context.EncodeUInt64(ClaimWindowMs));
}

/// <summary>
/// The Ed25519 key that signs one deposit's vouchers. It is not an account key. Use a new key for each
/// deposit, and keep its exported bytes under owner-only custody until the deposit is closed.
/// </summary>
public sealed class KaigiVoucherKeyV1 : KaigiSecretV1
{
    private readonly byte[] publicKey;
    public KaigiVoucherKeyV1(ReadOnlySpan<byte> seed) : base(seed, "voucher key")
    {
        try { publicKey = Borrow(KaigiProofNativeV1.VoucherPublicKey); }
        catch { Dispose(); throw; }
    }

    /// <summary>Create a new key from the operating system's random source.</summary>
    public static KaigiVoucherKeyV1 Generate()
    {
        var seed = RandomNumberGenerator.GetBytes(ByteLength);
        try { return new KaigiVoucherKeyV1(seed); }
        finally { CryptographicOperations.ZeroMemory(seed); }
    }

    /// <summary>The public key that the deposit names.</summary>
    public byte[] PublicKey => (byte[])publicKey.Clone();

    /// <summary>Acknowledge service. The host keeps only the newest voucher.</summary>
    public KaigiUsageVoucherV1 Sign(KaigiUsageVoucherBodyV1 body)
    {
        ArgumentNullException.ThrowIfNull(body);
        return KaigiUsageVoucherV1.FromFrame(Borrow(seed => KaigiProofNativeV1.SignVoucher(body.Frame, seed)));
    }

    public override string ToString() => "KaigiVoucherKeyV1([REDACTED])";
}

/// <summary>
/// What a member acknowledges to the host. The payer is the member's original account, the serial names the
/// deposit the voucher draws on, and the cumulative time is all service received since that deposit.
/// </summary>
public sealed class KaigiUsageVoucherBodyV1 : IEquatable<KaigiUsageVoucherBodyV1>
{
    private const string TypeName = "iroha_data_model::kaigi::session::KaigiUsageVoucherBodyV1";
    private readonly byte[] instance;

    /// <summary>Acknowledge service in one call.</summary>
    public KaigiUsageVoucherBodyV1(KaigiCallInstanceV1 call, string payer, ulong serial, ulong cumulativeMs)
        : this((call ?? throw new ArgumentNullException(nameof(call))).NetworkId, call.InstanceBytes, payer, serial, cumulativeMs) { }
    internal KaigiUsageVoucherBodyV1(NetworkId networkId, ReadOnlySpan<byte> instance, string payer, ulong serial, ulong cumulativeMs)
    {
        NetworkId = networkId;
        this.instance = KaigiValidationV1.Hash(instance, nameof(instance));
        Payer = TransactionEncodingContext.CanonicalizeAccountId(payer, nameof(payer));
        if (cumulativeMs == 0) throw KaigiProofExceptionV1.InvalidStatement("a voucher must acknowledge some service");
        Serial = serial; CumulativeMs = cumulativeMs;
    }
    public NetworkId NetworkId { get; }
    /// <summary>Run of the call that was served.</summary>
    public byte[] Instance => (byte[])instance.Clone();
    public string Payer { get; }
    public ulong Serial { get; }
    public ulong CumulativeMs { get; }

    /// <summary>Canonical Norito frame.</summary>
    public byte[] Frame => NoritoCodec.Encode(TypeName, Encode(), NoritoCodec.CanonicalLayoutFlags);

    /// <summary>Digest that the voucher key signs.</summary>
    public byte[] SigningDigest() => KaigiProofNativeV1.VoucherDigest(Frame);

    internal byte[] Encode()
    {
        var context = new TransactionEncodingContext(Payer);
        return KaigiWireV1.Struct(NetworkId.AsSpan().ToArray(), instance, context.EncodeAccountId(Payer),
            context.EncodeUInt64(Serial), context.EncodeUInt64(CumulativeMs));
    }
    public bool Equals(KaigiUsageVoucherBodyV1? other) => other is not null && Encode().AsSpan().SequenceEqual(other.Encode());
    public override bool Equals(object? obj) => obj is KaigiUsageVoucherBodyV1 other && Equals(other);
    public override int GetHashCode() => HashCode.Combine(NetworkId, Serial, CumulativeMs);
}

/// <summary>A member's signed acknowledgement of service received. The member sends it to the host off the ledger.</summary>
public sealed class KaigiUsageVoucherV1 : IEquatable<KaigiUsageVoucherV1>
{
    private const string TypeName = "iroha_data_model::kaigi::session::KaigiUsageVoucherV1";
    private const int MaximumFrameBytes = 1024;
    private const int SignatureBytes = 64;
    private readonly byte[] signature;
    private KaigiUsageVoucherV1(KaigiUsageVoucherBodyV1 body, byte[] signature) { Body = body; this.signature = signature; }
    public KaigiUsageVoucherBodyV1 Body { get; }
    /// <summary>Ed25519 signature over the body's signing digest.</summary>
    public byte[] Signature => (byte[])signature.Clone();

    /// <summary>Read one canonical voucher frame. This does not check the signature.</summary>
    /// <exception cref="KaigiProofExceptionV1">The bytes are not one canonical voucher frame.</exception>
    public static KaigiUsageVoucherV1 FromFrame(ReadOnlySpan<byte> frame)
    {
        if (frame.Length > MaximumFrameBytes) throw KaigiProofExceptionV1.InvalidStatement("Kaigi usage voucher frame is too large");
        KaigiUsageVoucherV1 voucher;
        try
        {
            var fields = Reader(NoritoCodec.Decode(TypeName, frame).Payload);
            var body = Reader(fields.ReadField("body"));
            var signature = fields.ReadField("signature");
            if (signature.Length != SignatureBytes) throw KaigiProofExceptionV1.InvalidStatement($"a voucher signature must be {SignatureBytes} bytes");
            voucher = new(new KaigiUsageVoucherBodyV1(NetworkId.FromBytes(body.ReadField("network")), body.ReadField("instance"),
                AccountIdCodec.Decode(body.ReadField("payer"), "payer", nameof(frame), NoritoWireLayout.Compact).ToI105(),
                Reader(body.ReadField("serial")).ReadUInt64LittleEndian("serial"),
                Reader(body.ReadField("cumulative_ms")).ReadUInt64LittleEndian("cumulative_ms")),
                signature.ToArray());
        }
        catch (ArgumentException error)
        {
            throw KaigiProofExceptionV1.InvalidStatement($"invalid Kaigi usage voucher frame: {error.Message}", error);
        }
        // One encoding per voucher: trailing, padded and re-framed bytes differ here.
        return voucher.Frame.AsSpan().SequenceEqual(frame) ? voucher
            : throw KaigiProofExceptionV1.InvalidStatement("Kaigi usage voucher frame is not canonical");

        static CanonicalNoritoReader Reader(ReadOnlySpan<byte> bytes) => new(bytes, "Kaigi usage voucher", nameof(frame));
    }

    /// <summary>Canonical Norito frame.</summary>
    public byte[] Frame => NoritoCodec.Encode(TypeName, Encode(), NoritoCodec.CanonicalLayoutFlags);

    /// <summary>Check the signature under the public voucher key that the deposit names.</summary>
    /// <exception cref="KaigiProofExceptionV1">That key did not sign exactly this voucher.</exception>
    public void Verify(ReadOnlySpan<byte> voucherPublicKey) => KaigiProofNativeV1.VerifyVoucher(Frame, voucherPublicKey.ToArray());

    internal byte[] Encode() => KaigiWireV1.Struct(Body.Encode(), signature);
    public bool Equals(KaigiUsageVoucherV1? other) => other is not null && Encode().AsSpan().SequenceEqual(other.Encode());
    public override bool Equals(object? obj) => obj is KaigiUsageVoucherV1 other && Equals(other);
    public override int GetHashCode() => Body.GetHashCode();
}

/// <summary>A finished instruction that only typed calls have. <see cref="KaigiSessionCallsV1"/> builds it.</summary>
public sealed record KaigiSessionInstructionV1 : TransactionInstruction
{
    private readonly Func<TransactionEncodingContext, byte[][]> fields;
    internal KaigiSessionInstructionV1(string type, string wire, KaigiId callId, Func<TransactionEncodingContext, byte[][]> fields)
    {
        ArgumentNullException.ThrowIfNull(callId);
        WireId = $"iroha.kaigi.{wire}.v1";
        TypeName = $"iroha_data_model::isi::kaigi_session::{type}";
        CallId = callId; this.fields = fields;
    }
    public KaigiId CallId { get; }
    internal override string WireId { get; }
    internal override string TypeName { get; }
    internal override byte[] EncodePayload(TransactionEncodingContext context) => KaigiWireV1.Struct([CallId.Encode(context), .. fields(context)]);
}

/// <summary>
/// One builder per action that only typed calls have: media keys, payment for acknowledged service, and
/// removal of closed calls. They need the <c>iroha.kaigi.sessions.v1</c> addition. Creating, joining, leaving
/// and ending a call keep their own instructions. These builders make ledger instructions only; they do not
/// carry media or establish media keys between peers.
/// </summary>
public static class KaigiSessionCallsV1
{
    /// <summary>Vouch for the signer's media key in one call. Every change starts a new roster epoch.</summary>
    public static KaigiSessionInstructionV1 SetMediaKey(KaigiId callId, KaigiMediaKeyIdV1 mediaKey)
    {
        ArgumentNullException.ThrowIfNull(mediaKey);
        return ChangeMediaKey(callId, mediaKey.Bytes);
    }

    /// <summary>Withdraw the signer's media key, which ends the signer's part in media.</summary>
    public static KaigiSessionInstructionV1 WithdrawMediaKey(KaigiId callId) => ChangeMediaKey(callId, null);

    /// <summary>Set the price of the call. Only the host can, and only once.</summary>
    public static KaigiSessionInstructionV1 SetTariff(KaigiId callId, KaigiTariffV1 tariff)
    {
        ArgumentNullException.ThrowIfNull(tariff);
        return new("SetKaigiTariffV1", "tariff.set", callId, context => [tariff.Encode(context)]);
    }

    /// <summary>
    /// Open a deposit that pays for service in one call. The host can take at most this amount, only at the
    /// tariff, and only for service that the voucher key acknowledges. The ledger refuses a deposit whose
    /// instance or tariff differs from the stored one, and one that does not cover a minute.
    /// </summary>
    public static KaigiSessionInstructionV1 FundUsage(KaigiCallInstanceV1 call, KaigiTariffV1 tariff, KaigiVoucherKeyV1 voucherKey, string amount)
    {
        ArgumentNullException.ThrowIfNull(tariff);
        var quantity = NumericV1.QuantityValue.ParseCanonical(amount);
        if (!tariff.CoversOneMinute(quantity)) throw KaigiProofExceptionV1.InvalidStatement("a first deposit must cover at least one minute");
        return Fund(call, tariff, voucherKey, quantity);
    }

    /// <summary>Add any positive amount to the open deposit that names the same voucher key.</summary>
    public static KaigiSessionInstructionV1 TopUpUsage(KaigiCallInstanceV1 call, KaigiTariffV1 tariff, KaigiVoucherKeyV1 voucherKey, string amount)
    {
        ArgumentNullException.ThrowIfNull(tariff);
        var quantity = NumericV1.QuantityValue.ParseCanonical(amount);
        if (quantity.Mantissa.IsZero) throw KaigiProofExceptionV1.InvalidStatement("the amount must be positive");
        return Fund(call, tariff, voucherKey, quantity);
    }

    /// <summary>
    /// Claim payment with a member's newest voucher. The voucher must belong to this call and verify under the
    /// public voucher key of the member's certified deposit.
    /// </summary>
    public static KaigiSessionInstructionV1 ClaimUsage(KaigiCallInstanceV1 call, KaigiUsageVoucherV1 voucher, ReadOnlySpan<byte> voucherPublicKey)
    {
        ArgumentNullException.ThrowIfNull(call);
        ArgumentNullException.ThrowIfNull(voucher);
        if (!voucher.Body.NetworkId.Equals(call.NetworkId) || !voucher.Body.Instance.AsSpan().SequenceEqual(call.InstanceBytes))
            throw KaigiProofExceptionV1.InvalidStatement("the voucher belongs to another network or call instance");
        voucher.Verify(voucherPublicKey);
        return new("ClaimKaigiUsageV1", "usage.claim", call.CallId, _ => [voucher.Encode()]);
    }

    /// <summary>
    /// Return the rest of a deposit to the payer, the member's original account, and close it. The host can at
    /// any time; anyone can once the claim window has passed.
    /// </summary>
    public static KaigiSessionInstructionV1 RefundUsage(KaigiId callId, string payer)
    {
        var account = TransactionEncodingContext.CanonicalizeAccountId(payer, nameof(payer));
        return new("RefundKaigiUsageV1", "usage.refund", callId, context => [context.EncodeAccountId(account)]);
    }

    /// <summary>
    /// Remove a bounded part of a closed call. The ledger refuses this until seven days after the call closed.
    /// Repeat until the call is gone.
    /// </summary>
    public static KaigiSessionInstructionV1 Prune(KaigiId callId) => new("PruneKaigiV1", "prune", callId, static _ => []);

    private static KaigiSessionInstructionV1 ChangeMediaKey(KaigiId callId, byte[]? id) =>
        new("SetKaigiMediaKeyV1", "media_key.set", callId, _ => [KaigiWireV1.Option(id)]);

    private static KaigiSessionInstructionV1 Fund(KaigiCallInstanceV1 call, KaigiTariffV1 tariff, KaigiVoucherKeyV1 voucherKey, NumericV1.QuantityValue amount)
    {
        ArgumentNullException.ThrowIfNull(call);
        ArgumentNullException.ThrowIfNull(voucherKey);
        var publicKey = voucherKey.PublicKey;
        return new("FundKaigiUsageV1", "usage.fund", call.CallId,
            context => [call.InstanceBytes, tariff.Encode(context), publicKey, context.EncodeQuantity(amount)]);
    }
}
