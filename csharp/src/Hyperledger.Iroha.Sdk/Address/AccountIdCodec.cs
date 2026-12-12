using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Address;

/// <summary>
/// The one owner of the account-id wire form: its canonical I105 text, its Norito form and the
/// account a witness builds. Transaction, query and Torii submit codecs call this type; none of
/// them writes or reads an account id itself.
/// </summary>
/// <remarks>
/// The wire form is the 50-byte commitment of <c>specs/account_id_commitment.md</c> (section
/// 2.3): in Norito a byte string, its count then the raw ID bytes, in every layout. An id
/// carries no key or policy; a signer's key is the authority witness the id is compared with.
/// </remarks>
internal static class AccountIdCodec
{
    /// <summary>Account curve id to the Rust <c>Algorithm</c> wire tag of its public key.</summary>
    private static readonly Dictionary<CurveId, byte> PublicKeyWireTags = new()
    {
        [CurveId.Ed25519] = 0,
        [CurveId.Secp256k1] = 1,
        [CurveId.BlsNormal] = 2,
        [CurveId.BlsSmall] = 3,
        [CurveId.MlDsa] = 4,
        [CurveId.Gost256A] = 5,
        [CurveId.Gost256B] = 6,
        [CurveId.Gost256C] = 7,
        [CurveId.Gost512A] = 8,
        [CurveId.Gost512B] = 9,
        [CurveId.Sm2] = 10,
        [CurveId.MlDsa87] = 11,
        [CurveId.AigisSig2Sm3] = 12,
    };

    private static readonly Dictionary<byte, CurveId> CurvesByPublicKeyWireTag =
        PublicKeyWireTags.ToDictionary(static entry => entry.Value, static entry => entry.Key);

    /// <summary>The account a canonical I105 literal names.</summary>
    /// <exception cref="AccountAddressException">The literal is not a canonical I105 account id.</exception>
    internal static AccountAddress Parse(string canonicalAccountId) => AccountAddress.Parse(canonicalAccountId);

    /// <summary>The account an exact canonical I105 literal names.</summary>
    /// <exception cref="ArgumentException">The literal is not a canonical I105 account id.</exception>
    internal static AccountAddress RequireCanonical(string exact, string paramName)
    {
        try
        {
            return AccountAddress.Parse(exact);
        }
        catch (AccountAddressException exception)
        {
            throw new ArgumentException("Account id must be a canonical I105 account id.", paramName, exception);
        }
    }

    /// <summary>
    /// True when <paramref name="account"/> is the id of the single key <paramref name="publicKey"/>
    /// on <paramref name="curve"/>. The key is hashed, not admitted.
    /// </summary>
    internal static bool IsSingleKey(AccountAddress account, CurveId curve, ReadOnlySpan<byte> publicKey)
    {
        ArgumentNullException.ThrowIfNull(account);
        return AccountIdCommitment.AlgorithmName(curve) is not null
            && publicKey.Length <= ushort.MaxValue
            && account.CanonicalBytes().AsSpan().SequenceEqual(AccountIdCommitment.SingleKeyId(curve, publicKey));
    }

    /// <summary>The Rust <c>Algorithm</c> wire tag of a public key on <paramref name="curve"/>.</summary>
    internal static byte PublicKeyWireTag(CurveId curve) =>
        PublicKeyWireTags.TryGetValue(curve, out var tag)
            ? tag
            : throw new ArgumentException($"Unsupported account curve `{curve}` for managed Norito encoding.", nameof(curve));

    /// <summary>The account curve id of a public key whose Rust <c>Algorithm</c> wire tag is <paramref name="tag"/>.</summary>
    internal static byte CurveIdForPublicKeyWireTag(byte tag) =>
        CurvesByPublicKeyWireTag.TryGetValue(tag, out var curve)
            ? (byte)curve
            : throw new ArgumentException("Transaction public key algorithm is unknown.");

    /// <summary>
    /// The account id a witness builds (<c>AccountId::new(controller)</c>, section 5.1). The
    /// witness keys are hashed, not admitted: the result is only compared with an id. A multisig
    /// witness must carry its members in canonical order and pass the policy shape rules
    /// (section 5.3, step W3).
    /// </summary>
    /// <exception cref="ArgumentException">The witness breaks a commitment shape rule.</exception>
    internal static AccountAddress FromWitness(WireAuthorityWitness witness)
    {
        ArgumentNullException.ThrowIfNull(witness);
        try
        {
            return AccountAddress.FromCanonicalBytes(witness switch
            {
                WireSingleKeyWitness single => AccountIdCommitment.SingleKeyId(single.Curve, single.PublicKey),
                WireMultisigWitness multisig => AccountIdCommitment.MultisigId(
                    multisig.Version,
                    multisig.Threshold,
                    multisig.Members
                        .Select(static member => new AccountIdCommitmentMember(member.Curve, member.PublicKey, member.Weight))
                        .ToList()),
                _ => throw new ArgumentException("Unknown authority witness.", nameof(witness)),
            });
        }
        catch (AccountAddressException exception)
        {
            throw new ArgumentException($"Malformed authority witness: {exception.Message}", nameof(witness), exception);
        }
    }

    /// <summary>Writes an account id (the 50 ID bytes as a byte string) in <paramref name="layout"/>.</summary>
    internal static byte[] Encode(NoritoWireLayout layout, AccountAddress account)
    {
        ArgumentNullException.ThrowIfNull(account);
        return TransactionWireCodec.EncodeBytesVec(layout, account.CanonicalBytes());
    }

    /// <summary>
    /// Strictly reads one account id written in <paramref name="layout"/>: a byte string of
    /// exactly one ID that passes the section 2.3 parser.
    /// </summary>
    internal static AccountAddress Decode(
        ReadOnlySpan<byte> bytes,
        string context,
        string parameterName,
        NoritoWireLayout layout)
    {
        var id = TransactionWireCodec.DecodeBytesVec(bytes, context, parameterName, layout);
        try
        {
            return AccountAddress.FromCanonicalBytes(id);
        }
        catch (AccountAddressException exception)
        {
            throw new ArgumentException($"{context} is not one account id: {exception.Message}", parameterName, exception);
        }
    }
}
