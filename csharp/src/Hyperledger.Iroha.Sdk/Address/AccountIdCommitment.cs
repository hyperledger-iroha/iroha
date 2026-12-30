using System.Buffers.Binary;
using System.Text;
using Hyperledger.Iroha.Norito;

namespace Hyperledger.Iroha.Address;

/// <summary>One multisig member as the commitment hashes it: curve, key bytes and weight.</summary>
internal sealed record AccountIdCommitmentMember(CurveId Curve, byte[] PublicKey, ushort Weight);

/// <summary>
/// The account ID commitment of <c>specs/account_id_commitment.md</c>: the 50 ID bytes
/// <c>header · curve_id · BLAKE2b-384(preimage)</c> (section 2.2), their parser (section 2.3),
/// the preimages (section 3.2) and the canonical hex and I105 text forms (section 2.4). It
/// mirrors Rust <c>account/commitment.rs</c> and the Kotlin and Swift <c>AccountIdCommitment</c>.
/// </summary>
/// <remarks>
/// The ID carries no key or policy, so nothing is read out of it beyond its class and, for a
/// single key, the clear curve byte. Keys are only hashed here; key admission is the caller's
/// (<see cref="AccountAddress.FromPublicKey"/>).
/// </remarks>
internal static class AccountIdCommitment
{
    /// <summary>The length of every account ID.</summary>
    internal const int IdLength = 50;

    /// <summary>The BLAKE2b digest length, the last 48 ID bytes.</summary>
    internal const int DigestLength = 48;

    internal const byte HeaderSingleKey = 0x04;
    internal const byte HeaderMultisig = 0x0C;
    internal const byte HeaderProtocol = 0x14;
    internal const byte HeaderVersion = 0;
    internal const byte NormVersion = 2;
    internal const byte MultisigPolicyVersion = 1;

    /// <summary>The longest I105 payload (digits and checksum) a decoder converts to bytes.</summary>
    internal const int MaxI105PayloadSymbols = 16_384;

    /// <summary>The payload symbols of the longest ID literal: 60 digits and 6 checksum symbols.</summary>
    internal const int LongestIdPayloadSymbols = 66;

    private const byte SingleKeyTag = 0x00;
    private const byte MultisigTag = 0x01;
    private const byte SingleKeyExtendedTag = 0x02;
    private const int MaxNumericSentinelDigits = 5;
    private const int I105ChecksumSymbols = 6;
    private const int I105Base = 105;
    private const int Bech32mConst = 0x2BC830A3;

    /// <summary>The BLAKE2b personalization, the 16 ASCII bytes <c>iroha:acct:id:v1</c>.</summary>
    private static readonly byte[] Personalization = Encoding.ASCII.GetBytes("iroha:acct:id:v1");

    private static readonly Dictionary<CurveId, string> AlgorithmNames = new()
    {
        [CurveId.Ed25519] = "ed25519",
        [CurveId.MlDsa] = "ml-dsa",
        [CurveId.BlsNormal] = "bls_normal",
        [CurveId.Secp256k1] = "secp256k1",
        [CurveId.BlsSmall] = "bls_small",
        [CurveId.Gost256A] = "gost3410-2012-256-paramset-a",
        [CurveId.Gost256B] = "gost3410-2012-256-paramset-b",
        [CurveId.Gost256C] = "gost3410-2012-256-paramset-c",
        [CurveId.Gost512A] = "gost3410-2012-512-paramset-a",
        [CurveId.Gost512B] = "gost3410-2012-512-paramset-b",
        [CurveId.Sm2] = "sm2",
        [CurveId.MlDsa87] = "ml-dsa-87",
        [CurveId.AigisSig2Sm3] = "aigis-sig2-sm3",
    };

    private static readonly string[] I105Alphabet =
    [
        .. "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".Select(static ch => ch.ToString()),
        "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ", "ﾚ", "ｿ",
        "ﾂ", "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ヰ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ", "ｺ", "ｴ", "ﾃ", "ｱ",
        "ｻ", "ｷ", "ﾕ", "ﾒ", "ﾐ", "ｼ", "ヱ", "ﾋ", "ﾓ", "ｾ", "ｽ",
    ];

    private static readonly Dictionary<int, int> I105Index = I105Alphabet
        .Select(static (symbol, index) => (Rune: char.ConvertToUtf32(symbol, 0), index))
        .ToDictionary(static entry => entry.Rune, static entry => entry.index);

    private static readonly (string Sentinel, ushort Discriminant)[] NamedSentinels =
    [
        ("sora", AccountAddress.DefaultChainDiscriminant),
        ("test", AccountAddress.TestChainDiscriminant),
        ("dev", AccountAddress.DevChainDiscriminant),
    ];

    /// <summary>The canonical algorithm name of an assigned curve; <c>null</c> for any other byte.</summary>
    internal static string? AlgorithmName(CurveId curve) =>
        AlgorithmNames.TryGetValue(curve, out var name) ? name : null;

    /// <summary>The commitment digest of <paramref name="preimage"/> (section 3.1).</summary>
    internal static byte[] Digest(ReadOnlySpan<byte> preimage) =>
        Blake2b.Hash(preimage, DigestLength, Personalization);

    // ---- Preimages (section 3.2) ----

    /// <summary>
    /// The preimage of a single-key ID: <c>0x04</c>, then the single-key controller payload with
    /// the account curve identifier. The key bytes are hashed, not decoded.
    /// </summary>
    internal static byte[] SingleKeyPreimage(CurveId curve, ReadOnlySpan<byte> publicKey)
    {
        RequireAssigned(curve);
        if (publicKey.Length > ushort.MaxValue)
        {
            throw Refusal(AccountAddressErrorCode.InvalidPublicKey, "public key payload longer than 65,535 bytes");
        }

        var extended = publicKey.Length > byte.MaxValue;
        var keyOffset = extended ? 5 : 4;
        var preimage = new byte[keyOffset + publicKey.Length];
        preimage[0] = HeaderSingleKey;
        preimage[1] = extended ? SingleKeyExtendedTag : SingleKeyTag;
        preimage[2] = (byte)curve;
        if (extended)
        {
            BinaryPrimitives.WriteUInt16BigEndian(preimage.AsSpan(3), (ushort)publicKey.Length);
        }
        else
        {
            preimage[3] = (byte)publicKey.Length;
        }

        publicKey.CopyTo(preimage.AsSpan(keyOffset));
        return preimage;
    }

    /// <summary>
    /// The preimage of a multisig ID over <paramref name="members"/> in the order given. The
    /// policy must pass the shape rules of <c>MultisigPolicy::validate_canonical_members</c>, in
    /// Rust's order: version 1; 1 to 65,535 members; per member a key of at most 65,535 bytes, a
    /// non-zero weight and strictly increasing canonical order; a non-zero threshold no greater
    /// than the total weight. Members out of canonical order are refused, so no ID is ever
    /// computed over a non-canonical member list.
    /// </summary>
    internal static byte[] MultisigPreimage(byte version, ushort threshold, IReadOnlyList<AccountIdCommitmentMember> members)
    {
        ArgumentNullException.ThrowIfNull(members);
        if (version != MultisigPolicyVersion)
        {
            throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, $"unsupported multisig policy version: {version}");
        }

        if (members.Count is 0 or > ushort.MaxValue)
        {
            throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, "multisig policy must have 1 to 65,535 members");
        }

        var totalWeight = 0u;
        for (var index = 0; index < members.Count; index++)
        {
            var member = members[index] ?? throw new ArgumentNullException(nameof(members));
            RequireAssigned(member.Curve);
            if (member.PublicKey.Length > ushort.MaxValue)
            {
                throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, "public key payload longer than 65,535 bytes");
            }

            if (member.Weight == 0)
            {
                throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, "multisig member weight must be non-zero");
            }

            if (index > 0 && CompareMembers(members[index - 1], member) >= 0)
            {
                throw Refusal(
                    AccountAddressErrorCode.InvalidMultisigPolicy,
                    "multisig members are not in canonical order or repeat a key");
            }

            totalWeight += member.Weight;
        }

        if (threshold == 0)
        {
            throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, "multisig threshold must be non-zero");
        }

        if (threshold > totalWeight)
        {
            throw Refusal(AccountAddressErrorCode.InvalidMultisigPolicy, "multisig threshold exceeds the total member weight");
        }

        using var preimage = new MemoryStream();
        preimage.WriteByte(HeaderMultisig);
        preimage.WriteByte(MultisigTag);
        preimage.WriteByte(version);
        WriteUInt16(preimage, threshold);
        WriteUInt16(preimage, (ushort)members.Count);
        foreach (var member in members)
        {
            preimage.WriteByte((byte)member.Curve);
            WriteUInt16(preimage, member.Weight);
            WriteUInt16(preimage, (ushort)member.PublicKey.Length);
            preimage.Write(member.PublicKey);
        }

        return preimage.ToArray();
    }

    /// <summary>
    /// The preimage of a protocol ID: <c>0x14</c>, the framed <paramref name="domain"/>, the field
    /// count and the framed <paramref name="fields"/>, where a frame is <c>len:u64 BE · bytes</c>.
    /// The domain must be a versioned constant of the data model's protocol-domain registry.
    /// </summary>
    internal static byte[] ProtocolPreimage(ReadOnlySpan<byte> domain, IReadOnlyList<byte[]> fields)
    {
        ArgumentNullException.ThrowIfNull(fields);
        using var preimage = new MemoryStream();
        preimage.WriteByte(HeaderProtocol);
        WriteFrame(preimage, domain);
        WriteUInt64(preimage, (ulong)fields.Count);
        foreach (var field in fields)
        {
            WriteFrame(preimage, field ?? throw new ArgumentNullException(nameof(fields)));
        }

        return preimage.ToArray();
    }

    /// <summary>
    /// <paramref name="members"/> in <c>MultisigPolicy</c> canonical order: ascending by the
    /// algorithm's canonical name in ASCII bytes (a name sorts before any longer name it
    /// prefixes), then by key bytes. <c>PublicKey</c> wire-tag order differs and must not be used.
    /// </summary>
    internal static IReadOnlyList<AccountIdCommitmentMember> CanonicalMembers(IEnumerable<AccountIdCommitmentMember> members)
    {
        ArgumentNullException.ThrowIfNull(members);
        var sorted = members.ToList();
        sorted.Sort(CompareMembers);
        return sorted.AsReadOnly();
    }

    private static int CompareMembers(AccountIdCommitmentMember left, AccountIdCommitmentMember right)
    {
        var byName = Encoding.ASCII.GetBytes(RequireAssigned(left.Curve))
            .AsSpan()
            .SequenceCompareTo(Encoding.ASCII.GetBytes(RequireAssigned(right.Curve)));
        return byName != 0 ? byName : left.PublicKey.AsSpan().SequenceCompareTo(right.PublicKey);
    }

    // ---- IDs ----

    /// <summary>The ID of the single key <paramref name="publicKey"/> on <paramref name="curve"/>.</summary>
    internal static byte[] SingleKeyId(CurveId curve, ReadOnlySpan<byte> publicKey) =>
        Assemble(HeaderSingleKey, (byte)curve, SingleKeyPreimage(curve, publicKey));

    /// <summary>The ID of a multisig policy; <paramref name="members"/> must be in canonical order.</summary>
    internal static byte[] MultisigId(byte version, ushort threshold, IReadOnlyList<AccountIdCommitmentMember> members) =>
        Assemble(HeaderMultisig, 0, MultisigPreimage(version, threshold, members));

    /// <summary>The protocol ID derived from a registry <paramref name="domain"/> and its <paramref name="fields"/>.</summary>
    internal static byte[] ProtocolId(ReadOnlySpan<byte> domain, IReadOnlyList<byte[]> fields) =>
        Assemble(HeaderProtocol, 0, ProtocolPreimage(domain, fields));

    private static byte[] Assemble(byte header, byte curve, byte[] preimage)
    {
        var id = new byte[IdLength];
        id[0] = header;
        id[1] = curve;
        Digest(preimage).CopyTo(id.AsSpan(2));
        return id;
    }

    /// <summary>
    /// Parses exactly one ID (section 2.3) and returns a copy of its bytes. Checks, in order:
    /// empty input; the header's extension bit, class, version and normalization version; the
    /// length; the curve byte. Nothing else is read: any non-zero curve byte of a single-key ID
    /// parses, and the digest is opaque.
    /// </summary>
    /// <exception cref="AccountAddressException">The bytes are not one account ID.</exception>
    internal static byte[] Parse(ReadOnlySpan<byte> bytes)
    {
        if (bytes.IsEmpty)
        {
            throw Refusal(AccountAddressErrorCode.InvalidLength, "account ID is empty");
        }

        var accountClass = HeaderClass(bytes[0]);
        if (bytes.Length != IdLength)
        {
            throw Refusal(AccountAddressErrorCode.InvalidLength, $"account ID must be 50 bytes, found {bytes.Length}");
        }

        if ((accountClass == AddressClass.SingleKey) == (bytes[1] == 0))
        {
            throw Refusal(
                AccountAddressErrorCode.InvalidCurveByte,
                $"invalid curve byte {bytes[1]} for class {accountClass}");
        }

        return bytes.ToArray();
    }

    /// <summary>The class a parsed ID's header names.</summary>
    internal static AddressClass ClassOf(ReadOnlySpan<byte> id) => (AddressClass)((id[0] >> 3) & 0b11);

    // Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
    private static AddressClass HeaderClass(byte header)
    {
        if ((header & 1) != 0)
        {
            throw Refusal(AccountAddressErrorCode.UnexpectedExtensionFlag, "account ID header sets the extension flag");
        }

        var classBits = (header >> 3) & 0b11;
        if (classBits == 3)
        {
            throw Refusal(AccountAddressErrorCode.UnknownAddressClass, $"unknown account ID class: {classBits}");
        }

        var version = header >> 5;
        if (version != HeaderVersion)
        {
            throw Refusal(AccountAddressErrorCode.InvalidHeaderVersion, $"unsupported account ID header version: {version}");
        }

        var normVersion = (header >> 1) & 0b11;
        if (normVersion != NormVersion)
        {
            throw Refusal(
                AccountAddressErrorCode.InvalidNormVersion,
                $"unsupported account ID normalization version: {normVersion}");
        }

        return (AddressClass)classBits;
    }

    // ---- Canonical hex (section 2.4) ----

    /// <summary>The canonical hex form: <c>0x</c> and 100 lowercase hex digits.</summary>
    internal static string ToCanonicalHex(ReadOnlySpan<byte> id) => "0x" + Convert.ToHexStringLower(id);

    /// <summary>
    /// Parses the canonical hex form (<c>0x</c> and lowercase hex), then the bytes. Only a form of
    /// exactly 100 digits is decoded; any other digit count gives the parser's error for that
    /// many bytes: empty input, then the header byte, then the length.
    /// </summary>
    internal static byte[] ParseCanonicalHex(string text)
    {
        ArgumentNullException.ThrowIfNull(text);
        if (!text.StartsWith("0x", StringComparison.Ordinal))
        {
            throw Refusal(AccountAddressErrorCode.InvalidHexAddress, "canonical hex must start with 0x");
        }

        var digits = text.AsSpan(2);
        if (digits.Length % 2 != 0 || digits.ContainsAnyExcept("0123456789abcdef"))
        {
            throw Refusal(
                AccountAddressErrorCode.InvalidHexAddress,
                "canonical hex must be an even count of lowercase hex digits");
        }

        if (digits.Length != 2 * IdLength)
        {
            if (digits.IsEmpty)
            {
                throw Refusal(AccountAddressErrorCode.InvalidLength, "account ID is empty");
            }

            _ = HeaderClass(Convert.FromHexString(digits[..2])[0]);
            throw Refusal(
                AccountAddressErrorCode.InvalidLength,
                $"account ID must be 50 bytes, found {digits.Length / 2}");
        }

        return Parse(Convert.FromHexString(digits));
    }

    // ---- I105 (section 2.4) ----

    /// <summary>The I105 sentinel of <paramref name="discriminant"/>.</summary>
    internal static string Sentinel(ushort discriminant)
    {
        foreach (var (sentinel, named) in NamedSentinels)
        {
            if (named == discriminant)
            {
                return sentinel;
            }
        }

        return $"n{discriminant}";
    }

    /// <summary>
    /// The I105 literal of <paramref name="id"/> for <paramref name="discriminant"/>: the sentinel,
    /// the base-105 digits of the ID bytes (one <c>0</c> digit per leading zero byte) and the six
    /// Bech32m checksum symbols. Single-key and multisig literals have 59 digits, protocol 60.
    /// </summary>
    internal static string ToI105(ReadOnlySpan<byte> id, ushort discriminant)
    {
        var builder = new StringBuilder(Sentinel(discriminant));
        foreach (var digit in Base105Digits(id))
        {
            builder.Append(I105Alphabet[digit]);
        }

        foreach (var digit in ChecksumDigits(id))
        {
            builder.Append(I105Alphabet[digit]);
        }

        return builder.ToString();
    }

    /// <summary>
    /// Parses an I105 literal under the chain sentinel it carries and returns the chain
    /// discriminant and the ID bytes. A numeric sentinel (<c>n&lt;decimal&gt;</c>) is read with
    /// each canonical sentinel of one to five digits; every reading whose payload has at most 66
    /// symbols is converted, and of the longer readings only one: the reading under
    /// <paramref name="expected"/> when the literal carries it, otherwise the first that passes
    /// the alphabet and length checks. Two readings that both give an ID are refused with
    /// <c>ERR_UNSUPPORTED_ADDRESS_FORMAT</c>. Symbols are Unicode scalar values.
    /// </summary>
    /// <remarks>
    /// Errors: the text errors of section 2.4 (resource bound, alphabet, length, checksum,
    /// sentinel) or the parser's errors for the decoded bytes. For a numeric sentinel without a
    /// successful reading: the text error of the reading under <paramref name="expected"/>, else
    /// the first parser error of a converted reading, else the first reading's text error. The
    /// chain is not compared with <paramref name="expected"/> here.
    /// </remarks>
    internal static (ushort Discriminant, byte[] Id) DecodeI105(string literal, ushort? expected)
    {
        ArgumentNullException.ThrowIfNull(literal);
        foreach (var (sentinel, discriminant) in NamedSentinels)
        {
            if (literal.StartsWith(sentinel, StringComparison.Ordinal))
            {
                return (discriminant, Parse(DecodePayload(literal[sentinel.Length..])));
            }
        }

        if (!literal.StartsWith('n'))
        {
            throw Refusal(AccountAddressErrorCode.MissingI105Sentinel, "I105 literal has no chain-discriminant sentinel");
        }

        return DecodeNumeric(literal[1..], expected);
    }

    /// <summary>
    /// The checks that need no base conversion, in order: the resource bound, the alphabet and
    /// the minimum length. Returns the symbol count.
    /// </summary>
    private static int CheckPayload(string payload)
    {
        var symbols = 0;
        foreach (var _ in payload.EnumerateRunes())
        {
            symbols++;
        }

        if (symbols > MaxI105PayloadSymbols)
        {
            throw Refusal(
                AccountAddressErrorCode.DecodeResourceLimit,
                $"I105 payload has {symbols} symbols, more than {MaxI105PayloadSymbols}");
        }

        foreach (var rune in payload.EnumerateRunes())
        {
            if (!I105Index.ContainsKey(rune.Value))
            {
                throw Refusal(AccountAddressErrorCode.InvalidI105Char, $"invalid I105 symbol: {rune}");
            }
        }

        if (symbols <= I105ChecksumSymbols)
        {
            throw Refusal(AccountAddressErrorCode.I105TooShort, "I105 literal is too short");
        }

        return symbols;
    }

    /// <summary>Bytes of an I105 payload (digits, then checksum) whose checksum matches; not yet parsed.</summary>
    private static byte[] DecodePayload(string payload)
    {
        var symbols = CheckPayload(payload);
        var digits = new int[symbols];
        var position = 0;
        foreach (var rune in payload.EnumerateRunes())
        {
            digits[position++] = I105Index[rune.Value];
        }

        var body = symbols - I105ChecksumSymbols;
        var bytes = BytesOfBase105(digits.AsSpan(0, body));
        if (!ChecksumDigits(bytes).AsSpan().SequenceEqual(digits.AsSpan(body)))
        {
            throw Refusal(AccountAddressErrorCode.ChecksumMismatch, "I105 checksum mismatch");
        }

        return bytes;
    }

    private sealed record NumericCandidate(ushort Discriminant, string Payload);

    private enum ReadingKind
    {
        Id,
        Refused,
        Undecodable,
        Unread,
    }

    private sealed record NumericReading(
        ushort Discriminant,
        ReadingKind Kind,
        byte[]? Id = null,
        AccountAddressException? Error = null);

    private static (ushort Discriminant, byte[] Id) DecodeNumeric(string rest, ushort? expected)
    {
        var candidates = new NumericCandidate?[MaxNumericSentinelDigits];
        for (var digits = 1; digits <= MaxNumericSentinelDigits; digits++)
        {
            candidates[digits - 1] = NumericSentinel(rest, digits);
        }

        // The resource bound is checked on every reading before any conversion.
        var symbolCounts = new int[candidates.Length];
        var textErrors = new AccountAddressException?[candidates.Length];
        for (var index = 0; index < candidates.Length; index++)
        {
            if (candidates[index] is not { } candidate)
            {
                continue;
            }

            try
            {
                symbolCounts[index] = CheckPayload(candidate.Payload);
            }
            catch (AccountAddressException error)
            {
                textErrors[index] = error;
            }
        }

        foreach (var error in textErrors)
        {
            if (error is { Code: AccountAddressErrorCode.DecodeResourceLimit })
            {
                throw error;
            }
        }

        bool IsLong(int index) =>
            candidates[index] is not null && textErrors[index] is null && symbolCounts[index] > LongestIdPayloadSymbols;

        int? preferred = null;
        for (var index = 0; index < candidates.Length; index++)
        {
            if (expected is { } named && candidates[index]?.Discriminant == named)
            {
                preferred = index;
                break;
            }
        }

        int? convertedLong = preferred is { } preferredIndex && IsLong(preferredIndex) ? preferredIndex : null;
        for (var index = 0; convertedLong is null && index < candidates.Length; index++)
        {
            if (IsLong(index))
            {
                convertedLong = index;
            }
        }

        var readings = new List<NumericReading>();
        for (var index = 0; index < candidates.Length; index++)
        {
            if (candidates[index] is not { } candidate)
            {
                continue;
            }

            if (textErrors[index] is { } textError)
            {
                readings.Add(new NumericReading(candidate.Discriminant, ReadingKind.Undecodable, Error: textError));
            }
            else if (IsLong(index) && index != convertedLong)
            {
                readings.Add(new NumericReading(candidate.Discriminant, ReadingKind.Unread));
            }
            else
            {
                readings.Add(Read(candidate));
            }
        }

        return ResolveNumericReadings(readings, expected);
    }

    private static NumericReading Read(NumericCandidate candidate)
    {
        byte[] bytes;
        try
        {
            bytes = DecodePayload(candidate.Payload);
        }
        catch (AccountAddressException error)
        {
            return new NumericReading(candidate.Discriminant, ReadingKind.Undecodable, Error: error);
        }

        try
        {
            return new NumericReading(candidate.Discriminant, ReadingKind.Id, Id: Parse(bytes));
        }
        catch (AccountAddressException error)
        {
            return new NumericReading(candidate.Discriminant, ReadingKind.Refused, Error: error);
        }
    }

    /// <summary>
    /// The result of a numeric-sentinel literal's readings, shortest sentinel first: its one ID;
    /// two IDs are ambiguous; otherwise the text error of the reading under
    /// <paramref name="expected"/>, the first parser error, the first text error.
    /// </summary>
    private static (ushort Discriminant, byte[] Id) ResolveNumericReadings(
        IReadOnlyList<NumericReading> readings,
        ushort? expected)
    {
        (ushort Discriminant, byte[] Id)? decoded = null;
        foreach (var reading in readings)
        {
            if (reading.Kind != ReadingKind.Id)
            {
                continue;
            }

            if (decoded is not null)
            {
                throw Refusal(
                    AccountAddressErrorCode.UnsupportedAddressFormat,
                    "I105 literal reads as an ID under two sentinels");
            }

            decoded = (reading.Discriminant, reading.Id!);
        }

        if (decoded is { } found)
        {
            return found;
        }

        var preferred = readings.FirstOrDefault(reading => expected is { } named && reading.Discriminant == named);
        if (preferred is { Kind: ReadingKind.Undecodable })
        {
            throw preferred.Error!;
        }

        if (readings.FirstOrDefault(static reading => reading.Kind == ReadingKind.Refused) is { } refused)
        {
            throw refused.Error!;
        }

        if (readings.FirstOrDefault(static reading => reading.Kind == ReadingKind.Undecodable) is { } undecodable)
        {
            throw undecodable.Error!;
        }

        throw Refusal(AccountAddressErrorCode.MissingI105Sentinel, "I105 literal has no chain-discriminant sentinel");
    }

    /// <summary>A canonical numeric sentinel of <paramref name="digits"/> decimal digits at the start of <paramref name="rest"/>.</summary>
    private static NumericCandidate? NumericSentinel(string rest, int digits)
    {
        if (rest.Length < digits)
        {
            return null;
        }

        var value = 0;
        for (var index = 0; index < digits; index++)
        {
            if (!char.IsAsciiDigit(rest[index]))
            {
                return null;
            }

            value = (value * 10) + (rest[index] - '0');
        }

        // A leading zero, or a named chain spelled as a number, is not canonical.
        if (value > ushort.MaxValue
            || !string.Equals(Sentinel((ushort)value), "n" + rest[..digits], StringComparison.Ordinal))
        {
            return null;
        }

        return new NumericCandidate((ushort)value, rest[digits..]);
    }

    /// <summary>
    /// Bytes of base-105 <paramref name="digits"/>, with one zero byte per leading zero digit. The
    /// number is kept in little-endian 32-bit limbs, as the Rust reference keeps it; each digit
    /// adds at most 6.72 bits, so a quarter of a limb per digit suffices.
    /// </summary>
    private static byte[] BytesOfBase105(ReadOnlySpan<int> digits)
    {
        var zeros = 0;
        while (zeros < digits.Length && digits[zeros] == 0)
        {
            zeros++;
        }

        var limbs = new uint[((digits.Length - zeros) / 4) + 1];
        var used = 0;
        for (var position = zeros; position < digits.Length; position++)
        {
            var carry = (ulong)digits[position];
            for (var limb = 0; limb < used; limb++)
            {
                var value = ((ulong)limbs[limb] * I105Base) + carry;
                limbs[limb] = (uint)value;
                carry = value >> 32;
            }

            if (carry != 0)
            {
                limbs[used++] = (uint)carry;
            }
        }

        var output = new List<byte>(zeros + (4 * used));
        output.AddRange(Enumerable.Repeat((byte)0, zeros));
        var leading = true;
        for (var limb = used - 1; limb >= 0; limb--)
        {
            for (var shift = 24; shift >= 0; shift -= 8)
            {
                var value = (byte)(limbs[limb] >> shift);
                if (leading && value == 0)
                {
                    continue;
                }

                leading = false;
                output.Add(value);
            }
        }

        return [.. output];
    }

    /// <summary>Base-105 digits of <paramref name="bytes"/>, most significant first, one <c>0</c> per leading zero byte.</summary>
    private static int[] Base105Digits(ReadOnlySpan<byte> bytes)
    {
        var value = bytes.ToArray();
        var leading = 0;
        while (leading < value.Length && value[leading] == 0)
        {
            leading++;
        }

        var digits = new List<int>();
        var start = leading;
        while (start < value.Length)
        {
            var remainder = 0;
            for (var index = start; index < value.Length; index++)
            {
                var accumulator = (remainder << 8) | value[index];
                value[index] = (byte)(accumulator / I105Base);
                remainder = accumulator % I105Base;
            }

            digits.Add(remainder);
            while (start < value.Length && value[start] == 0)
            {
                start++;
            }
        }

        digits.AddRange(Enumerable.Repeat(0, leading));
        digits.Reverse();
        return [.. digits];
    }

    /// <summary>The six Bech32m checksum values over hrp <c>snx</c> and the bytes in five-bit groups.</summary>
    private static int[] ChecksumDigits(ReadOnlySpan<byte> bytes)
    {
        const string hrp = "snx";
        var values = new List<int>();
        values.AddRange(hrp.Select(static ch => ch >> 5));
        values.Add(0);
        values.AddRange(hrp.Select(static ch => ch & 0x1F));

        var accumulator = 0;
        var bits = 0;
        foreach (var value in bytes)
        {
            accumulator = ((accumulator << 8) | value) & 0xFFF;
            bits += 8;
            while (bits >= 5)
            {
                bits -= 5;
                values.Add((accumulator >> bits) & 0x1F);
            }
        }

        if (bits > 0)
        {
            values.Add((accumulator << (5 - bits)) & 0x1F);
        }

        values.AddRange(Enumerable.Repeat(0, I105ChecksumSymbols));
        var polymod = Bech32Polymod(values) ^ Bech32mConst;
        var checksum = new int[I105ChecksumSymbols];
        for (var index = 0; index < checksum.Length; index++)
        {
            checksum[index] = (polymod >> (5 * (I105ChecksumSymbols - 1 - index))) & 0x1F;
        }

        return checksum;
    }

    private static int Bech32Polymod(IEnumerable<int> values)
    {
        ReadOnlySpan<int> generators = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3];
        var checksum = 1;
        foreach (var value in values)
        {
            var top = checksum >> 25;
            checksum = ((checksum & 0x1FF_FFFF) << 5) ^ value;
            for (var index = 0; index < generators.Length; index++)
            {
                if (((top >> index) & 1) != 0)
                {
                    checksum ^= generators[index];
                }
            }
        }

        return checksum;
    }

    private static string RequireAssigned(CurveId curve) =>
        AlgorithmName(curve) ?? throw Refusal(AccountAddressErrorCode.UnknownCurve, $"unassigned curve id: {(byte)curve}");

    private static void WriteUInt16(Stream output, ushort value)
    {
        Span<byte> encoded = stackalloc byte[sizeof(ushort)];
        BinaryPrimitives.WriteUInt16BigEndian(encoded, value);
        output.Write(encoded);
    }

    private static void WriteUInt64(Stream output, ulong value)
    {
        Span<byte> encoded = stackalloc byte[sizeof(ulong)];
        BinaryPrimitives.WriteUInt64BigEndian(encoded, value);
        output.Write(encoded);
    }

    private static void WriteFrame(Stream output, ReadOnlySpan<byte> bytes)
    {
        WriteUInt64(output, (ulong)bytes.Length);
        output.Write(bytes);
    }

    private static AccountAddressException Refusal(AccountAddressErrorCode code, string message) => new(code, message);
}
