using System.Buffers.Binary;
using System.Text;
using Hyperledger.Iroha.Address;
using Hyperledger.Iroha.Norito;
using Hyperledger.Iroha.Numeric;

namespace Hyperledger.Iroha.Torii;

/// <summary>
/// Exact decoders for canonical Norito <c>TransactionPayload</c> fields that
/// Torii draft responses must carry before the SDK returns them for local signing.
/// </summary>
internal static class ToriiSubmitValidation
{
    private static readonly UTF8Encoding StrictUtf8 = new(false, true);

    /// <summary>
    /// Decodes one canonical <c>AccountId</c> authority payload: the 50 ID bytes of
    /// <c>specs/account_id_commitment.md</c> section 2.3 as a compact byte string. An id
    /// carries no key or policy, so the key and multisig policy checks belong to the authority
    /// witness (<see cref="AccountIdCodec.FromWitness"/>).
    /// </summary>
    internal static AccountAddress RequireCanonicalAuthority(ReadOnlySpan<byte> payload) =>
        AccountIdCodec.Decode(payload, "Transaction authority", "payload", NoritoWireLayout.Compact);

    /// <summary>Requires an empty canonical transaction metadata map.</summary>
    internal static void RequireEmptyTransactionMetadata(ReadOnlySpan<byte> payload)
    {
        var cursor = new CompactTransactionCursor(payload);
        var count = cursor.TakeUInt64("metadata.count");
        if (count != 0 || !cursor.IsFinished)
        {
            throw new ArgumentException(
                "Transaction metadata must be empty; fee selection belongs in fee_payment.");
        }
    }

    /// <summary>Requires one canonical authority- or sponsor-paid fee payment intent.</summary>
    internal static void RequireCanonicalTransactionFeePayment(ReadOnlySpan<byte> payload)
    {
        var intent = new CompactTransactionCursor(payload);
        var payer = intent.TakeUInt32("fee_payment.payer");
        var value = new CompactTransactionCursor(intent.TakeField("fee_payment.value"));
        if (!intent.IsFinished)
        {
            throw new ArgumentException("Transaction fee_payment contains trailing bytes.");
        }

        switch (payer)
        {
            case 0:
                break;
            case 1:
            {
                var program = new CompactTransactionCursor(
                    value.TakeField("fee_payment.program_id"));
                _ = RequireCanonicalAuthority(
                    program.TakeField("fee_payment.program_id.sponsor"));
                var programName = DecodeCompactString(
                    program.TakeField("fee_payment.program_id.name"),
                    "fee_payment.program_id.name");
                if (!program.IsFinished
                    || string.IsNullOrEmpty(programName)
                    || !string.Equals(
                        programName.Normalize(NormalizationForm.FormC),
                        programName,
                        StringComparison.Ordinal)
                    || programName.Any(static character =>
                        char.IsWhiteSpace(character)
                        || char.IsControl(character)
                        || character is '@' or '#' or '$' or '/'))
                {
                    throw new ArgumentException(
                        "Sponsor fee_payment program id is not canonical.");
                }

                var programRevision = DecodeFramedUInt64(
                    ref value,
                    "fee_payment.program_revision");
                if (programRevision == 0)
                {
                    throw new ArgumentException(
                        "Sponsor fee_payment program revision must be positive.");
                }
                break;
            }
            default:
                throw new ArgumentException("Transaction fee_payment payer is unknown.");
        }

        RequireCanonicalFeeChargeLimits(
            value.TakeField("fee_payment.charge_limits"));
        _ = DecodeOptionalPositiveUInt64(
            value.TakeField("fee_payment.gas_limit"),
            "fee_payment.gas_limit");
        if (!value.IsFinished)
        {
            throw new ArgumentException("Transaction fee_payment contains trailing bytes.");
        }
    }

    private static ulong DecodeFramedUInt64(ref CompactTransactionCursor cursor, string field)
    {
        var value = cursor.TakeField(field);
        if (value.Length != sizeof(ulong))
        {
            throw new ArgumentException($"{field} is not a canonical UInt64.");
        }

        return BinaryPrimitives.ReadUInt64LittleEndian(value);
    }

    private static void RequireCanonicalFeeChargeLimits(ReadOnlySpan<byte> payload)
    {
        var limits = new CompactTransactionCursor(payload);
        var count = limits.TakeUInt64("fee_payment.charge_limits.count");
        if (count > 2)
        {
            throw new ArgumentException(
                "Transaction fee_payment contains too many charge limits.");
        }

        var previousKind = -1;
        for (var index = 0UL; index < count; index++)
        {
            var limit = new CompactTransactionCursor(
                limits.TakeField("fee_payment.charge_limits.item"));
            var kindBytes = limit.TakeField("fee_payment.charge_limits.item.kind");
            if (kindBytes.Length != sizeof(uint))
            {
                throw new ArgumentException("Fee charge kind is malformed.");
            }

            var kind = BinaryPrimitives.ReadUInt32LittleEndian(kindBytes);
            if (kind > 1 || checked((int)kind) <= previousKind)
            {
                throw new ArgumentException(
                    "Fee charge limits must be unique and ordered nexus before pipeline gas.");
            }

            RequireCanonicalAssetDefinitionAddress(
                limit.TakeField("fee_payment.charge_limits.item.asset_definition_id"));
            RequireCanonicalPositiveQuantity(
                limit.TakeField("fee_payment.charge_limits.item.max_amount"));
            if (!limit.IsFinished)
            {
                throw new ArgumentException("Fee charge limit contains trailing bytes.");
            }

            previousKind = checked((int)kind);
        }

        if (!limits.IsFinished)
        {
            throw new ArgumentException("Fee charge limits contain trailing bytes.");
        }
    }

    private static void RequireCanonicalAssetDefinitionAddress(ReadOnlySpan<byte> payload)
    {
        var cursor = new CompactTransactionCursor(payload);
        Span<byte> uuid = stackalloc byte[16];
        for (var index = 0; index < uuid.Length; index++)
        {
            if (cursor.TakeCompactLength("fee_payment.asset_definition_id") != 1)
            {
                throw new ArgumentException(
                    "Fee asset definition address is not canonically framed.");
            }
            uuid[index] = cursor.TakeByte("fee_payment.asset_definition_id");
        }

        if (!cursor.IsFinished
            || (uuid[6] >> 4) != 0x4
            || (uuid[8] & 0xc0) != 0x80)
        {
            throw new ArgumentException("Fee asset definition address is not canonical.");
        }
    }

    private static void RequireCanonicalPositiveQuantity(ReadOnlySpan<byte> payload)
    {
        var quantity = new CompactTransactionCursor(payload);
        var encodedMantissa = new CompactTransactionCursor(
            quantity.TakeField("fee_payment.max_amount.mantissa"));
        var mantissaLength = encodedMantissa.TakeUInt32("fee_payment.max_amount.mantissa.length");
        if (mantissaLength is 0 or > 64)
        {
            throw new ArgumentException("Fee maximum mantissa length is invalid.");
        }

        var mantissaBytes = encodedMantissa.TakeExact(
            checked((int)mantissaLength),
            "fee_payment.max_amount.mantissa");
        var scaleBytes = quantity.TakeField("fee_payment.max_amount.scale");
        if (!encodedMantissa.IsFinished
            || scaleBytes.Length != sizeof(uint)
            || !quantity.IsFinished)
        {
            throw new ArgumentException("Fee maximum is malformed.");
        }

        var mantissa = new System.Numerics.BigInteger(
            mantissaBytes,
            isUnsigned: false,
            isBigEndian: false);
        var scale = BinaryPrimitives.ReadUInt32LittleEndian(scaleBytes);
        if (mantissa.Sign <= 0 || scale > NumericV1.MaxScale)
        {
            throw new ArgumentException("Fee maximum must be a positive canonical quantity.");
        }

        NumericV1.QuantityValue canonical;
        try
        {
            canonical = NumericV1.QuantityValue.FromMantissa(mantissa, checked((int)scale));
        }
        catch (ArgumentException error)
        {
            throw new ArgumentException(
                "Fee maximum must be a positive canonical quantity.",
                error);
        }
        if (canonical.Mantissa != mantissa || checked((uint)canonical.Scale) != scale)
        {
            throw new ArgumentException("Fee maximum is not canonically normalized.");
        }
    }

    private static ulong? DecodeOptionalPositiveUInt64(
        ReadOnlySpan<byte> payload,
        string field)
    {
        var option = new CompactTransactionCursor(payload);
        var tag = option.TakeByte(field);
        if (tag == 0)
        {
            if (!option.IsFinished)
            {
                throw new ArgumentException($"{field} None encoding contains trailing bytes.");
            }
            return null;
        }
        if (tag != 1)
        {
            throw new ArgumentException($"{field} option tag is unknown.");
        }

        var value = DecodeFramedUInt64(ref option, field);
        if (value == 0 || !option.IsFinished)
        {
            throw new ArgumentException($"{field} must contain one positive UInt64.");
        }
        return value;
    }

    private static string DecodeCompactString(ReadOnlySpan<byte> payload, string field)
    {
        var cursor = new CompactTransactionCursor(payload);
        var length = cursor.TakeCompactLength(field);
        if (length > int.MaxValue)
        {
            throw new ArgumentException($"{field} length exceeds the runtime bound.");
        }

        var bytes = cursor.TakeExact(checked((int)length), field);
        if (!cursor.IsFinished)
        {
            throw new ArgumentException($"{field} contains trailing bytes.");
        }

        try
        {
            return StrictUtf8.GetString(bytes);
        }
        catch (DecoderFallbackException error)
        {
            throw new ArgumentException($"{field} is not strict UTF-8.", field, error);
        }
    }

    private ref struct CompactTransactionCursor
    {
        private readonly ReadOnlySpan<byte> input;
        private int offset;

        internal CompactTransactionCursor(ReadOnlySpan<byte> input)
        {
            this.input = input;
            offset = 0;
        }

        internal bool IsFinished => offset == input.Length;

        internal byte TakeByte(string field) => TakeExact(1, field)[0];

        internal ushort TakeUInt16(string field) =>
            BinaryPrimitives.ReadUInt16LittleEndian(TakeExact(sizeof(ushort), field));

        internal uint TakeUInt32(string field) =>
            BinaryPrimitives.ReadUInt32LittleEndian(TakeExact(sizeof(uint), field));

        internal ulong TakeUInt64(string field) =>
            BinaryPrimitives.ReadUInt64LittleEndian(TakeExact(sizeof(ulong), field));

        internal ulong TakeCompactLength(string field)
        {
            ulong result = 0;
            var shift = 0;
            while (true)
            {
                var value = TakeByte(field);
                var chunk = value & 0x7f;
                if (shift == 63 && chunk > 1)
                {
                    throw new ArgumentException($"{field} compact length exceeds UInt64.");
                }

                result |= (ulong)chunk << shift;
                if ((value & 0x80) == 0)
                {
                    if (shift > 0 && chunk == 0)
                    {
                        throw new ArgumentException($"{field} compact length is overlong.");
                    }

                    return result;
                }

                shift += 7;
                if (shift >= 64)
                {
                    throw new ArgumentException($"{field} compact length exceeds UInt64.");
                }
            }
        }

        internal ReadOnlySpan<byte> TakeField(string field)
        {
            var length = TakeCompactLength(field);
            if (length > int.MaxValue)
            {
                throw new ArgumentException($"{field} length exceeds the runtime bound.");
            }

            return TakeExact(checked((int)length), field);
        }

        internal ReadOnlySpan<byte> TakeExact(int length, string field)
        {
            if (length < 0 || offset > input.Length - length)
            {
                throw new ArgumentException($"{field} is truncated.");
            }

            var result = input.Slice(offset, length);
            offset += length;
            return result;
        }
    }
}
