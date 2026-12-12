using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;

namespace Hyperledger.Iroha.Transactions;

/// <summary>
/// The controller a signed transaction or query carries next to its authority
/// (<c>specs/account_id_commitment.md</c> section 5.2; Rust <c>account/witness.rs</c>). It is
/// outside the signed payload and the transaction hash, and it must build the authority.
/// </summary>
internal abstract record WireAuthorityWitness;

/// <summary>A single key: its account curve and the key bytes without an algorithm tag.</summary>
internal sealed record WireSingleKeyWitness(CurveId Curve, byte[] PublicKey) : WireAuthorityWitness;

/// <summary>A multisig policy, members in the order the witness carries them.</summary>
internal sealed record WireMultisigWitness(byte Version, ushort Threshold, IReadOnlyList<WireMultisigWitnessMember> Members)
    : WireAuthorityWitness;

/// <summary>One multisig member: curve, key bytes and weight.</summary>
internal sealed record WireMultisigWitnessMember(CurveId Curve, byte[] PublicKey, ushort Weight);

/// <summary>
/// The Norito form of <see cref="WireAuthorityWitness"/>: the variant's <c>u32</c> tag
/// (<c>Single</c> 0, <c>Multisig</c> 1), then each field length-framed; an algorithm is its
/// <c>u32</c> wire tag and a key a <c>Vec&lt;u8&gt;</c>. An Ed25519 single-key witness is 50 bytes
/// in the default compact layout. The decoder checks framing and the algorithm tag and validates
/// no key, as Rust does; the binding check (<c>Binds</c>) compares the account the witness builds.
/// </summary>
internal static class AuthorityWitnessCodec
{
    private const uint SingleTag = 0;
    private const uint MultisigTag = 1;

    internal static byte[] Encode(NoritoWireLayout layout, WireAuthorityWitness witness)
    {
        ArgumentNullException.ThrowIfNull(witness);
        var writer = new CanonicalNoritoWriter(layout);
        switch (witness)
        {
            case WireSingleKeyWitness single:
                writer.WriteEnumTag(SingleTag);
                writer.WriteField(EncodeAlgorithm(layout, single.Curve));
                writer.WriteField(TransactionWireCodec.EncodeBytesVec(layout, single.PublicKey));
                break;
            case WireMultisigWitness multisig:
                var members = new CanonicalNoritoWriter(layout);
                members.WriteSequenceLength(checked((ulong)multisig.Members.Count));
                foreach (var member in multisig.Members)
                {
                    var memberWriter = new CanonicalNoritoWriter(layout);
                    memberWriter.WriteField(EncodeAlgorithm(layout, member.Curve));
                    memberWriter.WriteField(TransactionWireCodec.EncodeBytesVec(layout, member.PublicKey));
                    memberWriter.WriteField(TransactionWireCodec.EncodeUInt16(layout, member.Weight));
                    members.WriteField(memberWriter.ToArray());
                }

                var policy = new CanonicalNoritoWriter(layout);
                policy.WriteField([multisig.Version]);
                policy.WriteField(TransactionWireCodec.EncodeUInt16(layout, multisig.Threshold));
                policy.WriteField(members.ToArray());
                writer.WriteEnumTag(MultisigTag);
                writer.WriteField(policy.ToArray());
                break;
            default:
                throw new ArgumentException("Unknown authority witness.", nameof(witness));
        }

        return writer.ToArray();
    }

    /// <summary>Strictly reads exactly one witness written in <paramref name="layout"/>.</summary>
    internal static WireAuthorityWitness Decode(
        ReadOnlySpan<byte> bytes,
        string context,
        string parameterName,
        NoritoWireLayout layout)
    {
        var reader = new CanonicalNoritoReader(bytes, context, parameterName, layout);
        var tag = reader.ReadEnumTag("discriminant");
        switch (tag)
        {
            case SingleTag:
            {
                var algorithm = reader.ReadField("algorithm");
                var key = reader.ReadField("public_key");
                reader.RequireEnd();
                return new WireSingleKeyWitness(
                    DecodeAlgorithm(algorithm, $"{context}.algorithm", parameterName, layout),
                    TransactionWireCodec.DecodeBytesVec(key, $"{context}.public_key", parameterName, layout));
            }
            case MultisigTag:
            {
                var body = reader.ReadField("policy");
                reader.RequireEnd();
                var policy = new CanonicalNoritoReader(body, $"{context}.policy", parameterName, layout);
                var version = policy.ReadField("version");
                var threshold = policy.ReadField("threshold");
                var membersField = policy.ReadField("members");
                policy.RequireEnd();
                if (version.Length != 1)
                {
                    throw new ArgumentException($"{context}.policy.version must be one byte.", parameterName);
                }

                var members = new CanonicalNoritoReader(membersField, $"{context}.policy.members", parameterName, layout);
                var count = members.ReadBoundedSequenceLength("count", minimumElementBytes: 1);
                var decoded = new List<WireMultisigWitnessMember>();
                for (var index = 0; index < count; index++)
                {
                    var memberContext = $"{context}.policy.members[{index}]";
                    var member = new CanonicalNoritoReader(
                        members.ReadField($"[{index}]"), memberContext, parameterName, layout);
                    var algorithm = member.ReadField("algorithm");
                    var key = member.ReadField("public_key");
                    var weight = member.ReadField("weight");
                    member.RequireEnd();
                    decoded.Add(new WireMultisigWitnessMember(
                        DecodeAlgorithm(algorithm, $"{memberContext}.algorithm", parameterName, layout),
                        TransactionWireCodec.DecodeBytesVec(key, $"{memberContext}.public_key", parameterName, layout),
                        TransactionWireCodec.DecodeUInt16(weight, $"{memberContext}.weight", parameterName)));
                }

                members.RequireEnd();
                return new WireMultisigWitness(
                    version[0],
                    TransactionWireCodec.DecodeUInt16(threshold, $"{context}.policy.threshold", parameterName),
                    decoded.AsReadOnly());
            }
            default:
                throw new ArgumentException($"{context} has unknown discriminant {tag}.", parameterName);
        }
    }

    /// <summary>
    /// True when the witness builds <paramref name="authority"/>
    /// (<c>AccountId::new(controller) == authority</c>, section 5.1). The comparison is the
    /// account-id owner's (<see cref="AccountIdCodec"/>).
    /// </summary>
    internal static bool Binds(WireAuthorityWitness witness, WireAccountController authority) =>
        AccountIdCodec.SameAccount(AccountIdCodec.FromWitness(witness), authority);

    /// <summary>
    /// Decodes a single-key witness and requires it to build the account id
    /// <paramref name="authorityField"/> carries: the check of a single-signature transaction's
    /// <c>authority_witness</c> and of a query's <c>authority_key</c> (sections 5.3 and 5.5).
    /// </summary>
    internal static WireSingleKeyWitness RequireSingleKeyBinding(
        ReadOnlySpan<byte> witnessField,
        ReadOnlySpan<byte> authorityField,
        string context,
        string parameterName,
        NoritoWireLayout layout)
    {
        if (Decode(witnessField, context, parameterName, layout) is not WireSingleKeyWitness witness)
        {
            throw new ArgumentException($"{context} must be a single-key witness.", parameterName);
        }

        var authority = AccountIdCodec.Decode(authorityField, $"{context} authority", parameterName, layout);
        if (!Binds(witness, authority))
        {
            throw new ArgumentException($"{context} does not build the authority.", parameterName);
        }

        return witness;
    }

    /// <summary>True when the witness builds the admitted account <paramref name="authority"/>.</summary>
    internal static bool Binds(WireAuthorityWitness witness, AccountAddress authority)
    {
        ArgumentNullException.ThrowIfNull(authority);
        return Binds(witness, AccountIdCodec.ToWireController(authority));
    }

    private static byte[] EncodeAlgorithm(NoritoWireLayout layout, CurveId curve)
    {
        var writer = new CanonicalNoritoWriter(layout);
        writer.WriteEnumTag(AccountIdCodec.PublicKeyWireTag(curve));
        return writer.ToArray();
    }

    private static CurveId DecodeAlgorithm(
        ReadOnlySpan<byte> bytes,
        string context,
        string parameterName,
        NoritoWireLayout layout)
    {
        var reader = new CanonicalNoritoReader(bytes, context, parameterName, layout);
        var tag = reader.ReadEnumTag("tag");
        reader.RequireEnd();
        if (tag > byte.MaxValue)
        {
            throw new ArgumentException($"{context} is an unknown algorithm wire tag {tag}.", parameterName);
        }

        try
        {
            return (CurveId)AccountIdCodec.CurveIdForPublicKeyWireTag((byte)tag);
        }
        catch (ArgumentException exception)
        {
            throw new ArgumentException($"{context} is an unknown algorithm wire tag {tag}.", parameterName, exception);
        }
    }
}
