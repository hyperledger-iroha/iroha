namespace Hyperledger.Iroha.Address;

/// <summary>
/// An account ID: the 50 bytes <c>header · curve_id · BLAKE2b-384(preimage)</c> of
/// <c>specs/account_id_commitment.md</c> sections 2 and 3. The ID commits to its controller and
/// carries no key or policy: a signer's key or a multisig policy travels beside the ID (the
/// authority witness), and binding is <c>FromPublicKey(key) == account</c>.
/// </summary>
/// <remarks>
/// Ordering is the lexicographic order of the ID bytes, so single-key IDs sort before multisig
/// IDs, which sort before protocol IDs.
/// </remarks>
public sealed class AccountAddress : IEquatable<AccountAddress>, IComparable<AccountAddress>
{
    public const ushort DefaultChainDiscriminant = 0x02F1;
    public const ushort DevChainDiscriminant = 0x0000;
    public const ushort TestChainDiscriminant = 0x0171;

    /// <summary>The length of every account ID.</summary>
    public const int IdLength = AccountIdCommitment.IdLength;

    private readonly byte[] id;

    private AccountAddress(byte[] id)
    {
        this.id = id;
    }

    /// <summary>The class the header names.</summary>
    public AddressClass AddressClass => AccountIdCommitment.ClassOf(id);

    /// <summary>The canonical hex form: <c>0x</c> and 100 lowercase hex digits.</summary>
    public string CanonicalHex => AccountIdCommitment.ToCanonicalHex(id);

    /// <summary>
    /// The clear curve byte of a single-key ID; <c>null</c> for multisig and protocol IDs. An
    /// unassigned curve parses (section 2.3), so the value need not be a named
    /// <see cref="CurveId"/>.
    /// </summary>
    public CurveId? CurveIdentifier => AddressClass == AddressClass.SingleKey ? (CurveId)id[1] : null;

    /// <summary>The header version, always 0.</summary>
    public byte HeaderVersion => AccountIdCommitment.HeaderVersion;

    /// <summary>The normalization version of the commitment layout, always 2.</summary>
    public byte NormalizationVersion => AccountIdCommitment.NormVersion;

    /// <summary>The 50 ID bytes.</summary>
    public byte[] CanonicalBytes() => [.. id];

    /// <summary>The commitment digest, the last 48 ID bytes.</summary>
    public byte[] Digest() => id[2..];

    /// <inheritdoc />
    public bool Equals(AccountAddress? other) =>
        other is not null && id.AsSpan().SequenceEqual(other.id);

    /// <inheritdoc />
    public override bool Equals(object? obj) => obj is AccountAddress other && Equals(other);

    /// <inheritdoc />
    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.AddBytes(id);
        return hash.ToHashCode();
    }

    /// <inheritdoc />
    public int CompareTo(AccountAddress? other) =>
        other is null ? 1 : id.AsSpan().SequenceCompareTo(other.id);

    public static bool operator ==(AccountAddress? left, AccountAddress? right) =>
        Equals(left, right);

    public static bool operator !=(AccountAddress? left, AccountAddress? right) =>
        !Equals(left, right);

    /// <summary>Parses exactly one ID (section 2.3).</summary>
    /// <exception cref="AccountAddressException">The bytes are not one account ID.</exception>
    public static AccountAddress FromCanonicalBytes(ReadOnlySpan<byte> payload) =>
        new(AccountIdCommitment.Parse(payload));

    /// <summary>Parses the canonical hex form (section 2.4): <c>0x</c> and 100 lowercase hex digits.</summary>
    /// <exception cref="AccountAddressException">The text is not the canonical hex form of an ID.</exception>
    public static AccountAddress FromCanonicalHex(string canonicalHex) =>
        new(AccountIdCommitment.ParseCanonicalHex(canonicalHex));

    /// <summary>
    /// The single-key ID of <paramref name="publicKey"/>, the algorithm's canonical public-key
    /// bytes on <paramref name="curveIdentifier"/>. The key is admitted first: its envelope
    /// here, then the curve's complete key check in the native ABI-34 validator.
    /// </summary>
    /// <exception cref="AccountAddressException">The curve is unassigned or the key is not admitted.</exception>
    public static AccountAddress FromPublicKey(
        ReadOnlySpan<byte> publicKey,
        CurveId curveIdentifier = CurveId.Ed25519)
    {
        if (AccountIdCommitment.AlgorithmName(curveIdentifier) is null)
        {
            throw new AccountAddressException(
                AccountAddressErrorCode.UnknownCurve,
                $"unknown curve id: {(byte)curveIdentifier}");
        }

        AccountPublicKeyEnvelope.Validate(curveIdentifier, publicKey);
        AccountAddressNative.AdmitPublicKey(curveIdentifier, publicKey);
        return new AccountAddress(AccountIdCommitment.SingleKeyId(curveIdentifier, publicKey));
    }

    /// <summary>
    /// The multisig ID of a policy (section 3.2): version 1, members in <c>MultisigPolicy</c>
    /// canonical order (by algorithm name, then key bytes; see
    /// <see cref="CanonicalMultisigMembers"/>), non-zero weights and a non-zero threshold no
    /// greater than the total weight. Keys are hashed, not admitted; the node admits them when the
    /// account is registered.
    /// </summary>
    /// <exception cref="AccountAddressException">The policy breaks a shape rule.</exception>
    public static AccountAddress FromMultisigPolicy(
        byte version,
        ushort threshold,
        IReadOnlyList<(CurveId Curve, byte[] PublicKey, ushort Weight)> members)
    {
        ArgumentNullException.ThrowIfNull(members);
        return new AccountAddress(AccountIdCommitment.MultisigId(
            version,
            threshold,
            members.Select(static member => new AccountIdCommitmentMember(
                member.Curve,
                member.PublicKey ?? throw new ArgumentNullException(nameof(members)),
                member.Weight)).ToList()));
    }

    /// <summary>
    /// <paramref name="members"/> in <c>MultisigPolicy</c> canonical order: ascending by the
    /// algorithm's canonical name in ASCII bytes, then by key bytes.
    /// </summary>
    public static IReadOnlyList<(CurveId Curve, byte[] PublicKey, ushort Weight)> CanonicalMultisigMembers(
        IEnumerable<(CurveId Curve, byte[] PublicKey, ushort Weight)> members)
    {
        ArgumentNullException.ThrowIfNull(members);
        return AccountIdCommitment
            .CanonicalMembers(members.Select(static member => new AccountIdCommitmentMember(
                member.Curve,
                member.PublicKey ?? throw new ArgumentNullException(nameof(members)),
                member.Weight)))
            .Select(static member => (member.Curve, member.PublicKey, member.Weight))
            .ToList()
            .AsReadOnly();
    }

    /// <summary>
    /// Parses a canonical I105 literal (section 2.4). With <paramref name="expectedDiscriminant"/>
    /// the literal must carry that chain's sentinel; for a numeric sentinel the reading under it
    /// is preferred and its text error reported first.
    /// </summary>
    /// <exception cref="AccountAddressException">The literal is not a canonical I105 account ID.</exception>
    public static AccountAddress Parse(string encoded, ushort? expectedDiscriminant = null)
    {
        ArgumentNullException.ThrowIfNull(encoded);

        var trimmed = encoded.Trim();
        if (trimmed.Length == 0)
        {
            throw new AccountAddressException(AccountAddressErrorCode.InvalidLength, "invalid length for address payload");
        }

        if (!string.Equals(trimmed, encoded, StringComparison.Ordinal))
        {
            throw new AccountAddressException(
                AccountAddressErrorCode.UnsupportedAddressFormat,
                "account address literals must not contain surrounding whitespace");
        }

        if (encoded.Contains('@', StringComparison.Ordinal))
        {
            throw new AccountAddressException(
                AccountAddressErrorCode.UnsupportedAddressFormat,
                "account address literals must not include @domain; use canonical I105 form");
        }

        if (encoded.StartsWith("0x", StringComparison.OrdinalIgnoreCase))
        {
            throw new AccountAddressException(
                AccountAddressErrorCode.UnsupportedAddressFormat,
                "canonical hex account addresses are not accepted; use canonical I105 form");
        }

        var (discriminant, id) = AccountIdCommitment.DecodeI105(encoded, expectedDiscriminant);
        if (expectedDiscriminant is { } expected && expected != discriminant)
        {
            throw new AccountAddressException(
                AccountAddressErrorCode.UnexpectedNetworkPrefix,
                $"unexpected i105 chain discriminant: expected {expected}, found {discriminant}");
        }

        return new AccountAddress(id);
    }

    /// <summary>
    /// The chain discriminant of an I105 literal. A numeric sentinel's digits can run into the
    /// payload, so the literal is decoded to find where the sentinel ends.
    /// </summary>
    internal static bool TryGetI105Discriminant(string encoded, out ushort discriminant)
    {
        try
        {
            (discriminant, _) = AccountIdCommitment.DecodeI105(encoded, null);
            return true;
        }
        catch (AccountAddressException)
        {
            discriminant = DefaultChainDiscriminant;
            return false;
        }
    }

    /// <summary>The I105 literal of this ID for <paramref name="chainDiscriminant"/>.</summary>
    public string ToI105(ushort chainDiscriminant = DefaultChainDiscriminant) =>
        AccountIdCommitment.ToI105(id, chainDiscriminant);

    public override string ToString() => ToI105();
}
