using System.Globalization;
using System.Text;
using System.Text.Json;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Transactions;

namespace Hyperledger.Iroha.Sdk.Tests;

/// <summary>
/// Proves the C# account-ID owner (<c>AccountIdCommitment</c>, <c>AccountAddress</c>,
/// <c>AccountIdCodec</c>) against every vector of <c>fixtures/account/id_commitment_vectors.json</c>
/// (<c>specs/account_id_commitment.md</c> section 10), as the Kotlin and Swift suites do.
/// Nothing here needs the native bridge: IDs are built from the vector preimages' inputs and
/// parsed in managed code.
/// </summary>
public sealed class AccountIdCommitmentVectorTests
{
    [Fact]
    public void CommitmentParametersAndCheckValuesMatch()
    {
        using var vectors = CommitmentVectors.Load();
        var commitment = vectors.RootElement.GetProperty("commitment");
        Assert.Equal("blake2b", commitment.GetProperty("function").GetString());
        Assert.Equal(AccountIdCommitment.DigestLength, commitment.GetProperty("digest_len").GetInt32());
        Assert.Equal(0, commitment.GetProperty("key_len").GetInt32());
        Assert.Equal("iroha:acct:id:v1", commitment.GetProperty("personalization_ascii").GetString());
        var personalization = Convert.FromHexString(commitment.GetProperty("personalization_hex").GetString()!);
        Assert.Equal(Encoding.ASCII.GetBytes("iroha:acct:id:v1"), personalization);
        Assert.Equal(new byte[16], Convert.FromHexString(commitment.GetProperty("salt_hex").GetString()!));

        var checkedValues = 0;
        foreach (var check in commitment.GetProperty("check_values").EnumerateArray())
        {
            var input = Convert.FromHexString(check.GetProperty("input_hex").GetString()!);
            var length = check.GetProperty("digest_len").GetInt32();
            var expected = check.GetProperty("digest_hex").GetString()!;
            Assert.Equal(expected, Convert.ToHexStringLower(Blake2b.Hash(input, length, personalization)));
            if (length == AccountIdCommitment.DigestLength)
            {
                Assert.Equal(expected, Convert.ToHexStringLower(AccountIdCommitment.Digest(input)));
            }
            else
            {
                // The 32-byte output with the same personalization must never appear.
                Assert.NotEqual(expected, Convert.ToHexStringLower(AccountIdCommitment.Digest(input))[..(2 * length)]);
            }

            checkedValues++;
        }

        Assert.Equal(2, checkedValues);
    }

    [Fact]
    public void LayoutAndCurveTableMatch()
    {
        using var vectors = CommitmentVectors.Load();
        var layout = vectors.RootElement.GetProperty("layout");
        Assert.Equal(AccountIdCommitment.IdLength, layout.GetProperty("id_len").GetInt32());
        Assert.Equal(AccountIdCommitment.HeaderSingleKey, layout.GetProperty("headers").GetProperty("single").GetByte());
        Assert.Equal(AccountIdCommitment.HeaderMultisig, layout.GetProperty("headers").GetProperty("multisig").GetByte());
        Assert.Equal(AccountIdCommitment.HeaderProtocol, layout.GetProperty("headers").GetProperty("protocol").GetByte());
        Assert.Equal(AccountAddress.DefaultChainDiscriminant, layout.GetProperty("chain_discriminants").GetProperty("sora").GetUInt16());
        Assert.Equal(AccountAddress.TestChainDiscriminant, layout.GetProperty("chain_discriminants").GetProperty("test").GetUInt16());

        var algorithms = vectors.RootElement.GetProperty("algorithms").EnumerateArray().ToArray();
        Assert.Equal(Enum.GetValues<CurveId>().Length, algorithms.Length);
        foreach (var algorithm in algorithms)
        {
            var curve = (CurveId)algorithm.GetProperty("curve_id").GetByte();
            Assert.True(Enum.IsDefined(curve), $"curve {(byte)curve} is not a CurveId");
            Assert.Equal(algorithm.GetProperty("algorithm").GetString(), AccountIdCommitment.AlgorithmName(curve));
            Assert.Equal(algorithm.GetProperty("public_key_wire_tag").GetByte(), AccountIdCodec.PublicKeyWireTag(curve));
        }
    }

    [Fact]
    public void EveryPositiveVectorIsBuiltRenderedAndParsed()
    {
        using var vectors = CommitmentVectors.Load();
        var count = 0;
        foreach (var vector in vectors.RootElement.GetProperty("positive").EnumerateArray())
        {
            var caseId = vector.GetProperty("case_id").GetString()!;
            var preimage = Convert.FromHexString(vector.GetProperty("preimage_hex").GetString()!);
            var id = Convert.FromHexString(vector.GetProperty("id_hex").GetString()!);
            var accountClass = vector.GetProperty("class").GetString()!;

            var (builtPreimage, builtId) = accountClass switch
            {
                "single" => BuildSingle(vector.GetProperty("controller")),
                "multisig" => BuildMultisig(vector.GetProperty("controller")),
                "protocol" => BuildProtocol(vector.GetProperty("protocol")),
                _ => throw new InvalidOperationException($"{caseId}: unknown class {accountClass}"),
            };
            Assert.True(preimage.AsSpan().SequenceEqual(builtPreimage), $"{caseId}: preimage");
            Assert.Equal(vector.GetProperty("preimage_len").GetInt32(), builtPreimage.Length);
            Assert.True(id.AsSpan().SequenceEqual(builtId), $"{caseId}: id");

            var account = AccountAddress.FromCanonicalBytes(id);
            Assert.Equal(
                accountClass switch { "single" => AddressClass.SingleKey, "multisig" => AddressClass.MultiSig, _ => AddressClass.Protocol },
                account.AddressClass);
            Assert.Equal(accountClass == "single" ? (CurveId?)id[1] : null, account.CurveIdentifier);
            Assert.Equal(id[2..], account.Digest());
            var canonicalHex = vector.GetProperty("canonical_hex").GetString()!;
            Assert.Equal(canonicalHex, account.CanonicalHex);
            Assert.Equal(account, AccountAddress.FromCanonicalHex(canonicalHex));

            foreach (var (sentinel, discriminant) in new[]
            {
                ("sora", AccountAddress.DefaultChainDiscriminant),
                ("test", AccountAddress.TestChainDiscriminant),
            })
            {
                var literal = vector.GetProperty("i105").GetProperty(sentinel).GetString()!;
                Assert.Equal(literal, account.ToI105(discriminant));
                Assert.Equal(account, AccountAddress.Parse(literal));
                Assert.Equal(account, AccountAddress.Parse(literal, discriminant));
                Assert.Equal(
                    AccountAddressErrorCode.UnexpectedNetworkPrefix,
                    Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(literal, 42)).Code);
            }

            var sora = vector.GetProperty("i105").GetProperty("sora").GetString()!;
            Assert.Equal(vector.GetProperty("i105_chars").GetInt32(), sora.EnumerateRunes().Count());
            Assert.Equal(vector.GetProperty("i105_utf8_bytes").GetInt32(), Encoding.UTF8.GetByteCount(sora));
            Assert.Equal(accountClass == "protocol" ? 60 : 59, sora.EnumerateRunes().Count() - "sora".Length - 6);

            foreach (var layout in new[] { NoritoWireLayout.Compact, NoritoWireLayout.Dense })
            {
                var encoded = AccountIdCodec.Encode(layout, account);
                Assert.Equal(account, AccountIdCodec.Decode(encoded, "AccountId", "account", layout));
            }

            count++;
        }

        Assert.Equal(10, count);
    }

    [Fact]
    public void EveryNegativeParserAndTextVectorGivesItsError()
    {
        using var vectors = CommitmentVectors.Load();
        var count = 0;
        foreach (var vector in vectors.RootElement.GetProperty("negative").EnumerateArray())
        {
            var caseId = vector.GetProperty("case_id").GetString()!;
            var layer = vector.GetProperty("layer").GetString()!;
            if (layer == "admission")
            {
                continue; // AdmissionVectorsBindOnlyTheWitnessThatBuildsTheAuthority
            }

            Func<AccountAddress> parse = layer switch
            {
                "id_bytes" => () => AccountAddress.FromCanonicalBytes(Convert.FromHexString(vector.GetProperty("input_hex").GetString()!)),
                "i105" => () => AccountAddress.Parse(
                    vector.GetProperty("input").GetString()!,
                    vector.GetProperty("chain_discriminant").GetUInt16()),
                "hex" => () => AccountAddress.FromCanonicalHex(vector.GetProperty("input").GetString()!),
                _ => throw new InvalidOperationException($"{caseId}: unknown layer {layer}"),
            };

            if (vector.GetProperty("outcome").GetString() == "parses")
            {
                var parsed = parse();
                var expected = vector.GetProperty("parsed");
                Assert.Equal("single", expected.GetProperty("class").GetString());
                Assert.Equal(AddressClass.SingleKey, parsed.AddressClass);
                Assert.Equal((CurveId)expected.GetProperty("curve_id").GetByte(), parsed.CurveIdentifier);
            }
            else
            {
                var error = Assert.Throws<AccountAddressException>(() => parse());
                Assert.True(
                    CommitmentVectors.ErrorCode(vector.GetProperty("expected_error").GetString()!) == error.Code,
                    $"{caseId}: expected {vector.GetProperty("expected_error").GetString()}, found {error.Code}");
            }

            count++;
        }

        Assert.Equal(16, count);
    }

    [Fact]
    public void AdmissionVectorsBindOnlyTheWitnessThatBuildsTheAuthority()
    {
        using var vectors = CommitmentVectors.Load();
        var root = vectors.RootElement;
        var count = 0;
        foreach (var vector in root.GetProperty("negative").EnumerateArray())
        {
            // An admission case is its own vector, or is nested in a parser vector whose ID it names.
            JsonElement admission;
            if (vector.TryGetProperty("admission", out var nested))
            {
                admission = nested;
            }
            else if (vector.GetProperty("layer").GetString() == "admission")
            {
                admission = vector;
            }
            else
            {
                continue;
            }

            var caseId = vector.GetProperty("case_id").GetString()!;
            var authority = CommitmentVectors.Authority(root, admission.GetProperty("authority").GetString()!);
            var witness = CommitmentVectors.Witness(root, admission.GetProperty("witness"));
            switch (admission.GetProperty("expected_error").GetString())
            {
                case "AuthorityWitnessMismatch":
                    Assert.False(AuthorityWitnessCodec.Binds(witness, authority), caseId);
                    break;
                case "MalformedAuthorityWitness":
                    // The members in wire-tag order: no commitment is computed over them.
                    var malformed = Assert.Throws<ArgumentException>(() => AuthorityWitnessCodec.Binds(witness, authority));
                    Assert.Contains("canonical order", malformed.Message, StringComparison.Ordinal);
                    var forbidden = Convert.FromHexString(admission.GetProperty("forbidden_id_hex").GetString()!);
                    Assert.NotEqual(forbidden, authority.CanonicalBytes());
                    break;
                case "ProtocolAuthority":
                    // W1 precedes every witness check; the managed decoder refuses the class.
                    Assert.Equal(AddressClass.Protocol, authority.AddressClass);
                    break;
                case "UnexpectedMultisigSignatures":
                case "MissingMultisigSignatures":
                    // Bundle cases: the managed codec refuses every bundle and every multisig
                    // authority (TransactionWireCodec.DecodeSignedTransaction), so only the
                    // witness that would otherwise bind is checked here.
                    Assert.True(AuthorityWitnessCodec.Binds(witness, authority), caseId);
                    break;
                default:
                    throw new InvalidOperationException($"{caseId}: unknown admission error");
            }

            count++;
        }

        Assert.Equal(8, count);
    }

    [Fact]
    public void MembersSortInCanonicalOrderNotWireTagOrder()
    {
        using var vectors = CommitmentVectors.Load();
        var v8 = CommitmentVectors.Positive(vectors.RootElement, "V8").GetProperty("controller");
        var canonical = CommitmentVectors.Members(v8);
        var reversed = Enumerable.Reverse(canonical).ToList();
        Assert.Equal(canonical, AccountIdCommitment.CanonicalMembers(reversed), MemberComparer.Instance);
        Assert.Equal(
            canonical.Select(static member => (member.Curve, member.PublicKey, member.Weight)),
            AccountAddress.CanonicalMultisigMembers(reversed.Select(static member => (member.Curve, member.PublicKey, member.Weight))));
        Assert.Equal(
            AccountAddressErrorCode.InvalidMultisigPolicy,
            Assert.Throws<AccountAddressException>(() => AccountIdCommitment.MultisigId(1, v8.GetProperty("threshold").GetUInt16(), reversed)).Code);
    }

    [Fact]
    public void NumericSentinelLiteralsResolveAsTheReferenceDoes()
    {
        using var vectors = CommitmentVectors.Load();
        var account = AccountAddress.FromCanonicalBytes(
            Convert.FromHexString(CommitmentVectors.Positive(vectors.RootElement, "V1").GetProperty("id_hex").GetString()!));
        foreach (ushort discriminant in new ushort[] { 1, 5, 41, 999, 4_242, 65_535 })
        {
            var literal = account.ToI105(discriminant);
            Assert.StartsWith("n" + discriminant.ToString(CultureInfo.InvariantCulture), literal, StringComparison.Ordinal);
            Assert.Equal(account, AccountAddress.Parse(literal));
            Assert.Equal(account, AccountAddress.Parse(literal, discriminant));
            Assert.True(AccountAddress.TryGetI105Discriminant(literal, out var found));
            Assert.Equal(discriminant, found);
        }

        // A sentinel with a leading zero has no canonical reading at all.
        foreach (var sentinel in new[] { "n0", "n05", "n0005" })
        {
            var literal = sentinel + account.ToI105(5)[2..];
            Assert.Equal(
                AccountAddressErrorCode.MissingI105Sentinel,
                Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(literal)).Code);
        }

        // A named chain spelled as a number, or a number above u16, is read only through its
        // shorter canonical prefixes, whose payloads then fail.
        foreach (var sentinel in new[] { "n753", "n369", "n65536" })
        {
            var literal = sentinel + account.ToI105(5)[2..];
            Assert.NotEqual(
                AccountAddressErrorCode.MissingI105Sentinel,
                Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(literal)).Code);
        }

        // Every reading is bounded before any conversion.
        var oversized = "n5" + new string('2', AccountIdCommitment.MaxI105PayloadSymbols + 1);
        Assert.Equal(
            AccountAddressErrorCode.DecodeResourceLimit,
            Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(oversized)).Code);
        var named = "sora" + new string('2', AccountIdCommitment.MaxI105PayloadSymbols + 1);
        Assert.Equal(
            AccountAddressErrorCode.DecodeResourceLimit,
            Assert.Throws<AccountAddressException>(() => AccountAddress.Parse(named)).Code);
    }

    private static (byte[] Preimage, byte[] Id) BuildSingle(JsonElement controller)
    {
        var curve = (CurveId)controller.GetProperty("curve_id").GetByte();
        Assert.Equal(controller.GetProperty("algorithm").GetString(), AccountIdCommitment.AlgorithmName(curve));
        var key = Convert.FromHexString(controller.GetProperty("public_key_hex").GetString()!);
        var id = AccountIdCommitment.SingleKeyId(curve, key);
        Assert.True(AccountIdCodec.IsSingleKey(AccountAddress.FromCanonicalBytes(id), curve, key));
        Assert.True(AuthorityWitnessCodec.Binds(new WireSingleKeyWitness(curve, key), AccountAddress.FromCanonicalBytes(id)));
        return (AccountIdCommitment.SingleKeyPreimage(curve, key), id);
    }

    private static (byte[] Preimage, byte[] Id) BuildMultisig(JsonElement controller)
    {
        var version = controller.GetProperty("version").GetByte();
        var threshold = controller.GetProperty("threshold").GetUInt16();
        var members = CommitmentVectors.Members(controller);
        var id = AccountIdCommitment.MultisigId(version, threshold, members);
        Assert.Equal(id, AccountAddress.FromMultisigPolicy(
            version,
            threshold,
            members.Select(static member => (member.Curve, member.PublicKey, member.Weight)).ToList()).CanonicalBytes());
        var witness = new WireMultisigWitness(
            version,
            threshold,
            members.Select(static member => new WireMultisigWitnessMember(member.Curve, member.PublicKey, member.Weight)).ToList());
        Assert.True(AuthorityWitnessCodec.Binds(witness, AccountAddress.FromCanonicalBytes(id)));
        return (AccountIdCommitment.MultisigPreimage(version, threshold, members), id);
    }

    private static (byte[] Preimage, byte[] Id) BuildProtocol(JsonElement protocol)
    {
        var domain = Convert.FromHexString(protocol.GetProperty("domain_hex").GetString()!);
        Assert.Equal(protocol.GetProperty("domain_ascii").GetString(), Encoding.ASCII.GetString(domain));
        var fields = protocol.GetProperty("fields_hex").EnumerateArray()
            .Select(static field => Convert.FromHexString(field.GetString()!))
            .ToList();
        return (AccountIdCommitment.ProtocolPreimage(domain, fields), AccountIdCommitment.ProtocolId(domain, fields));
    }

    private sealed class MemberComparer : IEqualityComparer<AccountIdCommitmentMember>
    {
        internal static readonly MemberComparer Instance = new();

        public bool Equals(AccountIdCommitmentMember? left, AccountIdCommitmentMember? right) =>
            left is not null && right is not null && left.Curve == right.Curve && left.Weight == right.Weight
            && left.PublicKey.AsSpan().SequenceEqual(right.PublicKey);

        public int GetHashCode(AccountIdCommitmentMember member) => HashCode.Combine(member.Curve, member.Weight);
    }
}

/// <summary>Access to <c>fixtures/account/id_commitment_vectors.json</c>.</summary>
internal static class CommitmentVectors
{
    internal static JsonDocument Load() =>
        JsonDocument.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Fixtures", "id_commitment_vectors.json")));

    internal static JsonElement Positive(JsonElement root, string caseId) =>
        root.GetProperty("positive").EnumerateArray().Single(vector => vector.GetProperty("case_id").GetString() == caseId);

    /// <summary>The multisig members of a vector controller, in the order listed (canonical order).</summary>
    internal static List<AccountIdCommitmentMember> Members(JsonElement controller) =>
        controller.GetProperty("members").EnumerateArray()
            .Select(static member => new AccountIdCommitmentMember(
                (CurveId)member.GetProperty("curve_id").GetByte(),
                Convert.FromHexString(member.GetProperty("public_key_hex").GetString()!),
                member.GetProperty("weight").GetUInt16()))
            .ToList();

    /// <summary>
    /// The account a vector reference names: a positive case's ID, or a negative case's own
    /// <c>input_hex</c> when the reference names that case.
    /// </summary>
    internal static AccountAddress Authority(JsonElement root, string caseId)
    {
        foreach (var vector in root.GetProperty("positive").EnumerateArray())
        {
            if (vector.GetProperty("case_id").GetString() == caseId)
            {
                return AccountAddress.FromCanonicalBytes(Convert.FromHexString(vector.GetProperty("id_hex").GetString()!));
            }
        }

        var negative = root.GetProperty("negative").EnumerateArray().Single(vector => vector.GetProperty("case_id").GetString() == caseId);
        return AccountAddress.FromCanonicalBytes(Convert.FromHexString(negative.GetProperty("input_hex").GetString()!));
    }

    /// <summary>A vector witness: a key named by <c>key_from</c> or given inline, or the members of <c>members_from</c>.</summary>
    internal static WireAuthorityWitness Witness(JsonElement root, JsonElement witness)
    {
        if (witness.GetProperty("kind").GetString() == "single")
        {
            if (witness.TryGetProperty("key_from", out var keyFrom))
            {
                var controller = Positive(root, keyFrom.GetString()!).GetProperty("controller");
                return new WireSingleKeyWitness(
                    (CurveId)controller.GetProperty("curve_id").GetByte(),
                    Convert.FromHexString(controller.GetProperty("public_key_hex").GetString()!));
            }

            var curve = Enum.GetValues<CurveId>().Single(value => AccountIdCommitment.AlgorithmName(value) == witness.GetProperty("algorithm").GetString());
            return new WireSingleKeyWitness(curve, Convert.FromHexString(witness.GetProperty("public_key_hex").GetString()!));
        }

        JsonElement source;
        List<AccountIdCommitmentMember> members;
        if (witness.TryGetProperty("members_from", out var membersFrom))
        {
            source = Positive(root, membersFrom.GetString()!).GetProperty("controller");
            members = Members(source);
        }
        else
        {
            source = witness;
            members = Members(witness);
        }

        if (witness.TryGetProperty("member_order", out var order))
        {
            // The members in the order the vector names by algorithm, such as wire-tag order.
            members = order.EnumerateArray()
                .Select(name => members.Single(member => AccountIdCommitment.AlgorithmName(member.Curve) == name.GetString()))
                .ToList();
        }

        var threshold = source.GetProperty("threshold").GetUInt16();
        var version = source.GetProperty("version").GetByte();
        return new WireMultisigWitness(
            version,
            threshold,
            members.Select(static member => new WireMultisigWitnessMember(member.Curve, member.PublicKey, member.Weight)).ToList());
    }

    internal static AccountAddressErrorCode ErrorCode(string code) => code switch
    {
        "ERR_INVALID_LENGTH" => AccountAddressErrorCode.InvalidLength,
        "ERR_UNEXPECTED_EXTENSION_FLAG" => AccountAddressErrorCode.UnexpectedExtensionFlag,
        "ERR_UNKNOWN_ADDRESS_CLASS" => AccountAddressErrorCode.UnknownAddressClass,
        "ERR_INVALID_HEADER_VERSION" => AccountAddressErrorCode.InvalidHeaderVersion,
        "ERR_INVALID_NORM_VERSION" => AccountAddressErrorCode.InvalidNormVersion,
        "ERR_INVALID_CURVE_BYTE" => AccountAddressErrorCode.InvalidCurveByte,
        "ERR_CHECKSUM_MISMATCH" => AccountAddressErrorCode.ChecksumMismatch,
        "ERR_UNEXPECTED_NETWORK_PREFIX" => AccountAddressErrorCode.UnexpectedNetworkPrefix,
        "ERR_UNSUPPORTED_ADDRESS_FORMAT" => AccountAddressErrorCode.UnsupportedAddressFormat,
        "ERR_MISSING_I105_SENTINEL" => AccountAddressErrorCode.MissingI105Sentinel,
        "ERR_I105_TOO_SHORT" => AccountAddressErrorCode.I105TooShort,
        "ERR_INVALID_I105_CHAR" => AccountAddressErrorCode.InvalidI105Char,
        "ERR_INVALID_HEX_ADDRESS" => AccountAddressErrorCode.InvalidHexAddress,
        "ERR_DECODE_RESOURCE_LIMIT" => AccountAddressErrorCode.DecodeResourceLimit,
        _ => throw new InvalidOperationException($"unknown error code {code}"),
    };
}
