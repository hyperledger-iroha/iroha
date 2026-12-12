using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Address;

/// <summary>
/// The one owner of the account-id wire form and of every read out of an account id: its
/// canonical I105 text, controller class, curve, public key and multisig policy. Transaction,
/// query and Torii submit codecs call this type; none of them writes or reads an account id
/// itself.
/// </summary>
/// <remarks>
/// Today the wire form is the embedded <c>AccountController</c>: tag 0 with the compact public
/// key (its <c>Algorithm</c> wire tag, then the key bytes), or tag 1 with the multisig policy.
/// <c>specs/account_id_commitment.md</c> replaces it with the 50-byte commitment; that change
/// lands here alone.
/// </remarks>
internal static class AccountIdCodec
{
    private const uint ControllerSingleTag = 0;
    private const uint ControllerMultisigTag = 1;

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

    /// <summary>The account a canonical I105 literal names, admitted by the native validator.</summary>
    /// <exception cref="AccountAddressException">The literal is not a canonical I105 account id.</exception>
    internal static AccountAddress Parse(string canonicalAccountId) => AccountAddress.Parse(canonicalAccountId);

    /// <summary>
    /// The account an exact canonical I105 literal names, admitted by the native validator.
    /// </summary>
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

    /// <summary>True when <paramref name="account"/> is the single key <paramref name="publicKey"/> on <paramref name="curve"/>.</summary>
    internal static bool IsSingleKey(AccountAddress account, CurveId curve, ReadOnlySpan<byte> publicKey)
    {
        ArgumentNullException.ThrowIfNull(account);
        return account.CurveIdentifier == curve && account.PublicKey.AsSpan().SequenceEqual(publicKey);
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

    /// <summary>The wire-level controller of a natively admitted account.</summary>
    internal static WireAccountController ToWireController(AccountAddress account)
    {
        ArgumentNullException.ThrowIfNull(account);
        if (account.GetMultisigPolicy() is { } policy)
        {
            var members = new WireMultisigMember[policy.Members.Count];
            for (var index = 0; index < members.Length; index++)
            {
                var member = policy.Members[index];
                members[index] = new WireMultisigMember(
                    TagPublicKey(member.Curve, member.PublicKey),
                    member.Weight);
            }

            return new WireMultisigController(policy.Version, policy.Threshold, Array.AsReadOnly(members));
        }

        return new WireSingleKeyController(TagPublicKey(account.CurveIdentifier!.Value, account.PublicKey));
    }

    /// <summary>
    /// The account id a witness builds (<c>AccountId::new(controller)</c>, section 5.1), in wire
    /// form. The witness keys are not admitted here: the result is only compared with an id.
    /// </summary>
    internal static WireAccountController FromWitness(WireAuthorityWitness witness)
    {
        ArgumentNullException.ThrowIfNull(witness);
        return witness switch
        {
            WireSingleKeyWitness single => new WireSingleKeyController(TagPublicKey(single.Curve, single.PublicKey)),
            WireMultisigWitness multisig => new WireMultisigController(
                multisig.Version,
                multisig.Threshold,
                multisig.Members
                    .Select(static member => new WireMultisigMember(TagPublicKey(member.Curve, member.PublicKey), member.Weight))
                    .ToList()
                    .AsReadOnly()),
            _ => throw new ArgumentException("Unknown authority witness.", nameof(witness)),
        };
    }

    /// <summary>True when two wire-level account ids are the same id.</summary>
    internal static bool SameAccount(WireAccountController left, WireAccountController right)
    {
        ArgumentNullException.ThrowIfNull(left);
        ArgumentNullException.ThrowIfNull(right);
        return Encode(NoritoWireLayout.Compact, left).AsSpan().SequenceEqual(Encode(NoritoWireLayout.Compact, right));
    }

    /// <summary>Writes an account id (<c>AccountController</c>) in <paramref name="layout"/>.</summary>
    internal static byte[] Encode(NoritoWireLayout layout, WireAccountController controller)
    {
        ArgumentNullException.ThrowIfNull(controller);
        var writer = new CanonicalNoritoWriter(layout);
        switch (controller)
        {
            case WireSingleKeyController single:
                writer.WriteEnumTag(ControllerSingleTag);
                writer.WriteField(TransactionWireCodec.EncodeConstVec(layout, single.TaggedPublicKey));
                break;
            case WireMultisigController multisig:
                var members = new CanonicalNoritoWriter(layout);
                members.WriteSequenceLength(checked((ulong)multisig.Members.Count));
                foreach (var member in multisig.Members)
                {
                    var memberWriter = new CanonicalNoritoWriter(layout);
                    memberWriter.WriteField(TransactionWireCodec.EncodeConstVec(layout, member.TaggedPublicKey));
                    memberWriter.WriteField(TransactionWireCodec.EncodeUInt16(layout, member.Weight));
                    members.WriteField(memberWriter.ToArray());
                }

                var policy = new CanonicalNoritoWriter(layout);
                policy.WriteField([multisig.Version]);
                policy.WriteField(TransactionWireCodec.EncodeUInt16(layout, multisig.Threshold));
                policy.WriteField(members.ToArray());
                writer.WriteEnumTag(ControllerMultisigTag);
                writer.WriteField(policy.ToArray());
                break;
            default:
                throw new ArgumentException("Unknown account controller.", nameof(controller));
        }

        return writer.ToArray();
    }

    /// <summary>Strictly reads one account id (<c>AccountController</c>) written in <paramref name="layout"/>.</summary>
    internal static WireAccountController Decode(
        ReadOnlySpan<byte> bytes,
        string context,
        string parameterName,
        NoritoWireLayout layout)
    {
        var reader = new CanonicalNoritoReader(bytes, context, parameterName, layout);
        var tag = reader.ReadEnumTag("discriminant");
        var body = reader.ReadField("controller");
        reader.RequireEnd();
        switch (tag)
        {
            case ControllerSingleTag:
                return new WireSingleKeyController(
                    TransactionWireCodec.DecodeConstVec(body, $"{context}.public_key", parameterName, layout));
            case ControllerMultisigTag:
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
                var decoded = new List<WireMultisigMember>();
                for (var index = 0; index < count; index++)
                {
                    var member = new CanonicalNoritoReader(
                        members.ReadField($"[{index}]"),
                        $"{context}.policy.members[{index}]",
                        parameterName,
                        layout);
                    var publicKey = member.ReadField("public_key");
                    var weight = member.ReadField("weight");
                    member.RequireEnd();
                    decoded.Add(new WireMultisigMember(
                        TransactionWireCodec.DecodeConstVec(publicKey, $"{context}.policy.members[{index}].public_key", parameterName, layout),
                        TransactionWireCodec.DecodeUInt16(weight, $"{context}.policy.members[{index}].weight", parameterName)));
                }

                members.RequireEnd();
                return new WireMultisigController(
                    version[0],
                    TransactionWireCodec.DecodeUInt16(threshold, $"{context}.policy.threshold", parameterName),
                    decoded.AsReadOnly());
            default:
                throw new ArgumentException($"{context} has unknown discriminant {tag}.", parameterName);
        }
    }

    private static byte[] TagPublicKey(CurveId curve, ReadOnlySpan<byte> publicKey)
    {
        var compactKey = new byte[publicKey.Length + 1];
        compactKey[0] = PublicKeyWireTag(curve);
        publicKey.CopyTo(compactKey.AsSpan(1));
        return compactKey;
    }
}
