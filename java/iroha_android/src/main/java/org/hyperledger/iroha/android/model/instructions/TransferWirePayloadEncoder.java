// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.android.model.instructions;

import org.hyperledger.iroha.sdk.address.AccountAddress;
import org.hyperledger.iroha.sdk.address.AccountIdCodec;
import org.hyperledger.iroha.android.address.AssetDefinitionIdEncoder;
import org.hyperledger.iroha.android.model.InstructionBox;
import org.hyperledger.iroha.android.numeric.NumericV1;
import org.hyperledger.iroha.norito.NoritoAdapters;
import org.hyperledger.iroha.norito.NoritoCodec;
import org.hyperledger.iroha.norito.NoritoDecoder;
import org.hyperledger.iroha.norito.NoritoEncoder;
import org.hyperledger.iroha.norito.NoritoHeader;
import org.hyperledger.iroha.norito.SchemaHash;
import org.hyperledger.iroha.norito.TypeAdapter;

import java.math.BigInteger;
import java.util.Arrays;
import java.util.List;
import java.util.Objects;


/**
 * Encodes asset transfer instructions in wire-framed Norito format.
 *
 * <p>This encoder creates wire payloads for transfer instructions that can be properly decoded by
 * the Rust Iroha server. The wire format uses:
 *
 * <ul>
 *   <li>Wire name: "iroha.transfer"
 *   <li>Payload: Norito-framed TransferBox enum with Asset variant
 * </ul>
 *
 * <p>The TransferBox::Asset variant contains:
 *
 * <ul>
 *   <li>source: AssetId (the asset to transfer from)
 *   <li>object: Quantity (amount to transfer)
 *   <li>destination: AccountId (recipient account)
 * </ul>
 */
public final class TransferWirePayloadEncoder {

  /** Wire name for transfer instructions in Iroha. */
  public static final String WIRE_NAME = "iroha.transfer";

  /** Schema path for TransferBox payloads. Must match Rust type name exactly. */
  private static final String SCHEMA_PATH = "iroha_data_model::isi::transfer::TransferBox";

  /** TransferBox enum discriminant for Asset variant. */
  private static final int TRANSFER_BOX_ASSET_DISCRIMINANT = 2;

  private static final TypeAdapter<Long> UINT8_ADAPTER = NoritoAdapters.uint(8);
  private static final TypeAdapter<Long> UINT16_ADAPTER = NoritoAdapters.uint(16);
  private static final TypeAdapter<Long> UINT32_ADAPTER = NoritoAdapters.uint(32);
  private static final TypeAdapter<byte[]> BYTE_VECTOR_ADAPTER = NoritoAdapters.byteVecAdapter();

  private TransferWirePayloadEncoder() {}

  /**
   * Encodes an asset transfer instruction as a wire-framed InstructionBox.
   *
   * @param assetId The internal asset balance-bucket literal as
   *     {@code <base58-asset-definition-id>#<i105-account-id>} with an optional
   *     {@code #dataspace:<id>} suffix. Public asset ids remain bare Base58
   *     asset-definition ids.
   * @param amount The canonical quantity to transfer as a string (e.g., "10" or "10.5")
   * @param destinationAccountId The recipient's canonical I105 account ID
   * @return InstructionBox with wire payload ready for Norito encoding
   */
  public static InstructionBox encodeAssetTransfer(
      String assetId, String amount, String destinationAccountId) {
    Objects.requireNonNull(assetId, "assetId");
    Objects.requireNonNull(amount, "amount");
    Objects.requireNonNull(destinationAccountId, "destinationAccountId");

    byte[] wirePayload = encodeTransferBox(assetId, amount, destinationAccountId);
    return InstructionBox.fromWirePayload(WIRE_NAME, wirePayload);
  }

  /** Encodes an asset transfer from a lossless validated quantity value. */
  public static InstructionBox encodeAssetTransfer(
      final String assetId,
      final NumericV1.QuantityValue quantity,
      final String destinationAccountId) {
    return encodeAssetTransfer(
        assetId, Objects.requireNonNull(quantity, "quantity").toString(), destinationAccountId);
  }

  /**
   * Encodes an {@code AccountId} bare payload using the same layout expected by transaction
   * instruction fields.
   */
  public static byte[] encodeAccountIdPayload(String accountId) {
    Objects.requireNonNull(accountId, "accountId");
    final AccountAddress parsed = AccountIdCodec.parseField(accountId, null);
    final NoritoEncoder encoder = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    new AccountIdAdapter().encode(encoder, parsed);
    return encoder.toByteArray();
  }

  /** Encodes a canonical {@code AssetDefinitionId} as a bare Norito payload. */
  public static byte[] encodeAssetDefinitionIdPayload(final String assetDefinitionId) {
    Objects.requireNonNull(assetDefinitionId, "assetDefinitionId");
    final AssetDefinitionId parsed = AssetDefinitionId.fromAddress(assetDefinitionId);
    final NoritoEncoder encoder = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    new AssetDefinitionIdAdapter().encode(encoder, parsed);
    return encoder.toByteArray();
  }

  /** Encodes a canonical non-negative {@code Quantity} as a bare Norito payload. */
  public static byte[] encodeQuantityPayload(final String quantity) {
    Objects.requireNonNull(quantity, "quantity");
    final QuantityValue parsed = parseQuantityAmount(quantity);
    final NoritoEncoder encoder = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    new QuantityAdapter().encode(encoder, parsed);
    return encoder.toByteArray();
  }

  /** Encodes a lossless validated {@code Quantity} as a bare Norito payload. */
  public static byte[] encodeQuantityPayload(final NumericV1.QuantityValue quantity) {
    return encodeQuantityPayload(Objects.requireNonNull(quantity, "quantity").toString());
  }

  /**
   * Decodes a bare {@code AccountId} payload produced by {@link #encodeAccountIdPayload}.
   *
   * <p>Norito carries only the 50 ID bytes, so callers must supply the target chain's I105
   * discriminant instead of relying on the process-global address default.
   */
  public static String decodeAccountIdPayload(byte[] payload, int chainDiscriminant) {
    return decodeAccountIdPayload(payload, chainDiscriminant, NoritoCodec.DEFAULT_FLAGS);
  }

  /** Decodes a bare {@code AccountAddress} payload with explicit chain and Norito flags. */
  public static String decodeAccountIdPayload(
      byte[] payload, int chainDiscriminant, int flags) {
    Objects.requireNonNull(payload, "payload");
    requireChainDiscriminant(chainDiscriminant);
    final NoritoDecoder decoder = new NoritoDecoder(payload, flags);
    final AccountAddress accountId = new AccountIdAdapter().decode(decoder);
    if (decoder.remaining() != 0) {
      throw new IllegalArgumentException("Trailing bytes after AccountId payload");
    }
    return AccountIdCodec.renderField(accountId, chainDiscriminant);
  }

  /** Decodes a Norito-framed {@code TransferBox::Asset} payload. */
  public static DecodedAssetTransfer decodeAssetTransferPayload(
      byte[] wirePayload, int chainDiscriminant) {
    Objects.requireNonNull(wirePayload, "wirePayload");
    requireChainDiscriminant(chainDiscriminant);
    final TransferAssetPayload payload =
        NoritoCodec.decode(wirePayload, new TransferAssetPayloadAdapter(), SCHEMA_PATH);
    return new DecodedAssetTransfer(
        payload.source().render(chainDiscriminant),
        payload.amount().render(),
        AccountIdCodec.renderField(payload.destination(), chainDiscriminant));
  }

  /** Decoded asset-transfer payload rendered as canonical SDK strings. */
  public static final class DecodedAssetTransfer {
    private final String assetId;
    private final String amount;
    private final String destinationAccountId;

    private DecodedAssetTransfer(
        final String assetId, final String amount, final String destinationAccountId) {
      this.assetId = assetId;
      this.amount = amount;
      this.destinationAccountId = destinationAccountId;
    }

    public String assetId() {
      return assetId;
    }

    public String amount() {
      return amount;
    }

    public String destinationAccountId() {
      return destinationAccountId;
    }
  }

  /**
   * Encodes the TransferBox payload with Norito framing.
   *
   * <p>Format: NoritoHeader + TransferBox::Asset(Transfer { source, object, destination })
   */
  private static byte[] encodeTransferBox(
      String assetIdStr, String amount, String destinationAccountIdStr) {
    // Parse quantity into mantissa and scale
    QuantityValue quantity = parseQuantityAmount(amount);

    // Parse string IDs into proper struct types
    AssetId assetId = AssetId.parse(assetIdStr);
    AccountAddress destinationAccountId = AccountIdCodec.parseField(destinationAccountIdStr, null);

    // Create the inner payload (Transfer struct contents)
    TypeAdapter<TransferAssetPayload> payloadAdapter = new TransferAssetPayloadAdapter();
    TransferAssetPayload payload =
        new TransferAssetPayload(assetId, quantity, destinationAccountId);

    // Encode with Norito framing (header + checksum)
    return NoritoCodec.encode(payload, SCHEMA_PATH, payloadAdapter);
  }

  /**
   * Parses a decimal amount string into mantissa and scale.
   *
   * <p>Example: "10.5" -> mantissa=105, scale=1
   */
  private static QuantityValue parseQuantityAmount(String amount) {
    final NumericV1.QuantityValue quantity = NumericV1.QuantityValue.parseCanonical(amount);
    return new QuantityValue(quantity.mantissa(), quantity.scale());
  }

  /** Represents a nominal Quantity value with mantissa and scale. */
  private static final class QuantityValue {
    private final BigInteger mantissa;
    private final int scale;

    QuantityValue(BigInteger mantissa, int scale) {
      this.mantissa = Objects.requireNonNull(mantissa);
      this.scale = scale;
      final NumericV1.QuantityValue canonical = NumericV1.QuantityValue.of(mantissa, scale);
      if (!canonical.mantissa().equals(mantissa) || canonical.scale() != scale) {
        throw new IllegalArgumentException("Asset transfer quantity is not canonically encoded");
      }
    }

    BigInteger mantissa() {
      return mantissa;
    }

    int scale() {
      return scale;
    }

    String render() {
      return NumericV1.QuantityValue.of(mantissa, scale).toString();
    }
  }

  /** Transfer payload for Asset transfers. */
  private static final class TransferAssetPayload {
    private final AssetId source;
    private final QuantityValue amount;
    private final AccountAddress destination;

    TransferAssetPayload(AssetId source, QuantityValue amount, AccountAddress destination) {
      this.source = Objects.requireNonNull(source);
      this.amount = Objects.requireNonNull(amount);
      this.destination = Objects.requireNonNull(destination);
    }

    AssetId source() {
      return source;
    }

    QuantityValue amount() {
      return amount;
    }

    AccountAddress destination() {
      return destination;
    }
  }

  /**
   * Rust: AssetDefinitionId is now a raw {@code [u8; 16]} payload wrapped by a canonical Base58
   * address on public surfaces.
   */
  private static final class AssetDefinitionId {
    private final byte[] definitionBytes;

    AssetDefinitionId(byte[] definitionBytes) {
      if (definitionBytes.length != 16) {
        throw new IllegalArgumentException(
            "definitionBytes must be 16 bytes, got " + definitionBytes.length);
      }
      this.definitionBytes = definitionBytes.clone();
    }

    byte[] definitionBytes() {
      return definitionBytes.clone();
    }

    /**
     * Create from a canonical unprefixed Base58 asset-definition address.
     */
    static AssetDefinitionId fromAddress(String address) {
      return new AssetDefinitionId(AssetDefinitionIdEncoder.parseAddressBytes(address));
    }
  }

  /**
   * Rust: AssetId { account: AccountId, definition: AssetDefinitionId }
   */
  private static final class AssetId {
    private final AccountAddress account;
    private final AssetDefinitionId definition;
    private final byte[] encodedAccountPayload;
    private final byte[] scopePayload;

    AssetId(
        AccountAddress account,
        AssetDefinitionId definition,
        byte[] encodedAccountPayload,
        byte[] scopePayload) {
      if (account == null && encodedAccountPayload == null) {
        throw new IllegalArgumentException("AssetId requires either account or encodedAccountPayload");
      }
      this.account = account;
      this.definition = Objects.requireNonNull(definition);
      this.encodedAccountPayload =
          encodedAccountPayload == null ? null : encodedAccountPayload.clone();
      this.scopePayload = Objects.requireNonNull(scopePayload).clone();
    }

    AccountAddress account() {
      return account;
    }

    AssetDefinitionId definition() {
      return definition;
    }

    byte[] encodedAccountPayload() {
      return encodedAccountPayload == null ? null : encodedAccountPayload.clone();
    }

    byte[] scopePayload() {
      return scopePayload.clone();
    }

    String render(final int chainDiscriminant) {
      final String accountId =
          account == null
              ? decodeAccountIdPayload(
                  encodedAccountPayload,
                  chainDiscriminant,
                  NoritoCodec.DEFAULT_FLAGS)
              : AccountIdCodec.renderField(account, chainDiscriminant);
      final String definitionAddress =
          AssetDefinitionIdEncoder.encodeFromBytes(definition.definitionBytes());
      final AssetBalanceScopePayload scope = decodeAssetBalanceScopePayload(scopePayload);
      if (scope.isGlobal()) {
        return definitionAddress + "#" + accountId;
      }
      return definitionAddress + "#" + accountId + "#dataspace:" + scope.dataspaceId();
    }

    /**
     * Parse from {@code <base58-asset-definition-id>#<i105-account-id>} with an optional
     * {@code #dataspace:<id>} suffix.
     */
    static AssetId parse(String assetIdStr) {
      final String trimmed = assetIdStr.trim();
      final String[] parts = trimmed.split("#", -1);
      if (parts.length < 2 || parts.length > 3) {
        throw new IllegalArgumentException(
            "Invalid AssetId format: expected <base58-asset-definition-id>#<i105-account-id> with optional #dataspace:<id>");
      }
      final String assetDefPart = parts[0];
      final String accountIdPart = parts[1];
      final AccountAddress accountId = AccountIdCodec.parseField(accountIdPart, null);

      if (!AssetDefinitionIdEncoder.isCanonicalAddress(assetDefPart)) {
        throw new IllegalArgumentException(
            "Invalid AssetId format: expected canonical <base58-asset-definition-id>#<i105-account-id>");
      }
      final AssetDefinitionId assetDef = AssetDefinitionId.fromAddress(assetDefPart);
      final byte[] scopePayload;
      if (parts.length == 2) {
        scopePayload = globalScopePayload();
      } else {
        final String scopePart = parts[2];
        if (!scopePart.startsWith("dataspace:")) {
          throw new IllegalArgumentException(
              "Invalid AssetId format: scope must use dataspace:<id> when present");
        }
        final String rawDataspace = scopePart.substring("dataspace:".length());
        final long dataspaceId;
        try {
          dataspaceId = Long.parseLong(rawDataspace);
        } catch (NumberFormatException ex) {
          throw new IllegalArgumentException(
              "Invalid AssetId format: dataspace scope must be an unsigned integer", ex);
        }
        if (dataspaceId < 0) {
          throw new IllegalArgumentException(
              "Invalid AssetId format: dataspace scope must be non-negative");
        }
        final AssetBalanceScopePayload scope = AssetBalanceScopePayload.dataspace(dataspaceId);
        scopePayload = encodeAssetBalanceScopePayload(scope);
      }

      return new AssetId(accountId, assetDef, null, scopePayload);
    }
  }

  /** Adapter for encoding TransferAssetPayload in Norito format. */
  private static final class TransferAssetPayloadAdapter
      implements TypeAdapter<TransferAssetPayload> {

    private static final TypeAdapter<AssetId> ASSET_ID_ADAPTER = new AssetIdAdapter();
    private static final TypeAdapter<AccountAddress> ACCOUNT_ID_ADAPTER = new AccountIdAdapter();

    @Override
    public void encode(NoritoEncoder encoder, TransferAssetPayload value) {
      // TransferBox enum tag (Asset = 2)
      UINT32_ADAPTER.encode(encoder, (long) TRANSFER_BOX_ASSET_DISCRIMINANT);

      // Norito enum variants have a layout-flagged length prefix for the variant payload.
      // Encode the Transfer struct to a child buffer first to compute length.
      NoritoEncoder child = encoder.childEncoder();
      encodeTransferStruct(child, value);
      byte[] variantPayload = child.toByteArray();

      // Write the canonical payload length.
      writePayloadLength(encoder, variantPayload.length);
      encoder.writeBytes(variantPayload);
    }

    /**
     * Encode Transfer<Asset, Quantity, Account> struct fields with canonical length prefixes.
     *
     * <p>In norito non-packed mode, each struct field is prefixed with a u64 (little-endian) length.
     */
    private void encodeTransferStruct(NoritoEncoder encoder, TransferAssetPayload value) {
      // Transfer struct fields in order with canonical length prefixes:
      // - source: AssetId (struct)
      // - object: Quantity
      // - destination: AccountId (struct)
      encodeFieldWithLength(encoder, ASSET_ID_ADAPTER, value.source());
      encodeFieldWithLength(encoder, new QuantityAdapter(), value.amount());
      encodeFieldWithLength(encoder, ACCOUNT_ID_ADAPTER, value.destination());
    }

    /**
     * Encode a field value with a u64 (little-endian, non-compact) length prefix.
     */
    private <T> void encodeFieldWithLength(NoritoEncoder encoder, TypeAdapter<T> adapter, T value) {
      NoritoEncoder child = encoder.childEncoder();
      adapter.encode(child, value);
      byte[] payload = child.toByteArray();
      writePayloadLength(encoder, payload.length);
      encoder.writeBytes(payload);
    }

    @Override
    public TransferAssetPayload decode(NoritoDecoder decoder) {
      final long discriminant = UINT32_ADAPTER.decode(decoder);
      if (discriminant != TRANSFER_BOX_ASSET_DISCRIMINANT) {
        throw new IllegalArgumentException("Unsupported TransferBox discriminant: " + discriminant);
      }
      final int payloadLength =
          checkedLength(
              decoder.readLength((decoder.flags() & NoritoHeader.COMPACT_LEN) != 0),
              "TransferBox::Asset payload");
      final byte[] payload = decoder.readBytes(payloadLength);
      final NoritoDecoder child = new NoritoDecoder(payload, decoder.flags());
      final TransferAssetPayload transfer = decodeTransferStruct(child);
      if (child.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after TransferBox::Asset payload");
      }
      return transfer;
    }

    private TransferAssetPayload decodeTransferStruct(NoritoDecoder decoder) {
      final AssetId source = decodeSizedTypedField(decoder, ASSET_ID_ADAPTER, "source");
      final QuantityValue amount =
          decodeSizedTypedField(decoder, new QuantityAdapter(), "amount");
      final AccountAddress destination = decodeSizedTypedField(decoder, ACCOUNT_ID_ADAPTER, "destination");
      return new TransferAssetPayload(source, amount, destination);
    }
  }

  /**
   * Adapter for encoding AssetDefinitionId as {@code [u8; 16]}.
   *
   * <p>Canonical SDK encoders use {@code COMPACT_LEN}, so each element length is a compact varint.
   */
  private static final class AssetDefinitionIdAdapter implements TypeAdapter<AssetDefinitionId> {

    @Override
    public void encode(NoritoEncoder encoder, AssetDefinitionId value) {
      encodeFixedByteArray(encoder, value.definitionBytes());
    }

    @Override
    public AssetDefinitionId decode(NoritoDecoder decoder) {
      return new AssetDefinitionId(decodeFixedByteArray(decoder, 16, "AssetDefinitionId"));
    }
  }

  /**
   * Adapter for {@code AccountId}: the payload of a {@code Vec<u8>} holding the 50 ID bytes, a
   * {@code u64} count then the raw bytes ({@code specs/account_id_commitment.md} section 2.3).
   */
  private static final class AccountIdAdapter implements TypeAdapter<AccountAddress> {
    @Override
    public void encode(NoritoEncoder encoder, AccountAddress value) {
      encoder.writeBytes(AccountIdCodec.encodePayload(value, encoder.flags()));
    }

    @Override
    public AccountAddress decode(NoritoDecoder decoder) {
      return AccountIdCodec.decodePayload(decoder.readBytes(decoder.remaining()), decoder.flags());
    }
  }

  /**
   * Adapter for encoding AssetId: { account: AccountId, definition: AssetDefinitionId, scope: AssetBalanceScope }
   *
   * <p>Canonical text input uses {@code AssetBalanceScope::Global} when no dataspace suffix is
   * present. Canonical Norito asset identifiers preserve the account and scope payload bytes
   * exactly as provided.
   */
  private static final class AssetIdAdapter implements TypeAdapter<AssetId> {
    private static final TypeAdapter<AccountAddress> ACCOUNT_ID_ADAPTER = new AccountIdAdapter();
    private static final TypeAdapter<AssetDefinitionId> ASSET_DEF_ID_ADAPTER =
        new AssetDefinitionIdAdapter();

    @Override
    public void encode(NoritoEncoder encoder, AssetId value) {
      // AssetId struct fields in order with canonical length prefixes:
      // 1. account: AccountId
      // 2. definition: AssetDefinitionId
      // 3. scope: AssetBalanceScope
      byte[] encodedAccountPayload = value.encodedAccountPayload();
      if (encodedAccountPayload != null) {
        writePayloadLength(encoder, encodedAccountPayload.length);
        encoder.writeBytes(encodedAccountPayload);
      } else {
        encodeFieldWithLength(encoder, ACCOUNT_ID_ADAPTER, value.account());
      }
      encodeFieldWithLength(encoder, ASSET_DEF_ID_ADAPTER, value.definition());
      byte[] scopePayload = value.scopePayload();
      writePayloadLength(encoder, scopePayload.length);
      encoder.writeBytes(scopePayload);
    }

    @Override
    public AssetId decode(NoritoDecoder decoder) {
      return new AssetId(
          decodeSizedTypedField(decoder, ACCOUNT_ID_ADAPTER, "AssetId.account"),
          decodeSizedTypedField(decoder, ASSET_DEF_ID_ADAPTER, "AssetId.definition"),
          null,
          decodeSizedRawField(decoder, "AssetId.scope"));
    }

    private <T> void encodeFieldWithLength(NoritoEncoder encoder, TypeAdapter<T> adapter, T value) {
      NoritoEncoder child = encoder.childEncoder();
      adapter.encode(child, value);
      byte[] payload = child.toByteArray();
      writePayloadLength(encoder, payload.length);
      encoder.writeBytes(payload);
    }
  }

  /**
   * Adapter for encoding Quantity values (mantissa + scale).
   *
   * <p>Quantity is a struct with two fields that need canonical length prefixes:
   * - mantissa: BigInt
   * - scale: u32
   */
  private static final class QuantityAdapter implements TypeAdapter<QuantityValue> {

    @Override
    public void encode(NoritoEncoder encoder, QuantityValue value) {
      // Quantity struct fields with canonical length prefixes:
      // 1. mantissa: BigInt
      // 2. scale: u32
      encodeFieldBigInt(encoder, value.mantissa());
      encodeFieldU32(encoder, value.scale());
    }

    @Override
    public QuantityValue decode(NoritoDecoder decoder) {
      final BigInteger mantissa = decodeFieldBigInt(decoder);
      final int scale = Math.toIntExact(decodeFieldU32(decoder));
      if (scale < 0 || scale > 28) {
        throw new IllegalArgumentException("Quantity scale exceeds Iroha limit of 28: " + scale);
      }
      return new QuantityValue(mantissa, scale);
    }

    /**
     * Encode BigInt field with a canonical length prefix.
     */
    private void encodeFieldBigInt(NoritoEncoder encoder, BigInteger value) {
      NoritoEncoder child = encoder.childEncoder();
      encodeBigInt(child, value);
      byte[] payload = child.toByteArray();
      writePayloadLength(encoder, payload.length);
      encoder.writeBytes(payload);
    }

    /**
     * Encode u32 field with a canonical length prefix.
     */
    private void encodeFieldU32(NoritoEncoder encoder, int value) {
      // u32 is always 4 bytes
      writePayloadLength(encoder, 4);
      UINT32_ADAPTER.encode(encoder, (long) value);
    }

    private void encodeBigInt(NoritoEncoder encoder, BigInteger value) {
      // Rust BigInt is encoded as:
      // 1. u32 length prefix (4 bytes, little-endian)
      // 2. Two's complement little-endian bytes
      byte[] twosCompBytes = toTwosComplementLittleEndian(value);
      // u32 length prefix
      encoder.writeUInt(twosCompBytes.length, 32);
      encoder.writeBytes(twosCompBytes);
    }

    private BigInteger decodeFieldBigInt(NoritoDecoder decoder) {
      final byte[] payload = decodeSizedRawField(decoder, "quantity mantissa");
      final NoritoDecoder child = new NoritoDecoder(payload, decoder.flags());
      final int byteLength = checkedLength(child.readUInt(32), "quantity mantissa byte length");
      final byte[] twosComplement = child.readBytes(byteLength);
      if (child.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after quantity mantissa payload");
      }
      final BigInteger value = decodeBigInt(twosComplement);
      if (!Arrays.equals(toTwosComplementLittleEndian(value), twosComplement)) {
        throw new IllegalArgumentException("Quantity mantissa is not canonical");
      }
      if (value.bitLength() >= 512) {
        throw new IllegalArgumentException(
            "Quantity mantissa exceeds Iroha limit of 512 bits: " + value.bitLength());
      }
      return value;
    }

    private long decodeFieldU32(NoritoDecoder decoder) {
      final byte[] payload = decodeSizedRawField(decoder, "quantity scale");
      if (payload.length != 4) {
        throw new IllegalArgumentException("quantity scale payload must be 4 bytes");
      }
      final NoritoDecoder child = new NoritoDecoder(payload, decoder.flags());
      final long value = UINT32_ADAPTER.decode(child);
      if (child.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after quantity scale payload");
      }
      return value;
    }

    private BigInteger decodeBigInt(byte[] payload) {
      if (payload.length == 0) {
        return BigInteger.ZERO;
      }
      final byte[] bigEndian = new byte[payload.length];
      for (int index = 0; index < payload.length; index++) {
        bigEndian[index] = payload[payload.length - 1 - index];
      }
      return new BigInteger(bigEndian);
    }

    /**
     * Convert BigInteger to minimal two's complement little-endian byte representation.
     *
     * <p>This matches Rust's BigInt::to_signed_bytes_le() from num-bigint.
     */
    private byte[] toTwosComplementLittleEndian(BigInteger value) {
      if (value.signum() == 0) {
        return new byte[0];
      }

      // Get two's complement representation (big-endian) from Java
      byte[] twosCompBE = value.toByteArray();

      // Reverse to little-endian
      byte[] result = new byte[twosCompBE.length];
      for (int i = 0; i < twosCompBE.length; i++) {
        result[i] = twosCompBE[twosCompBE.length - 1 - i];
      }

      // Trim trailing sign-extension bytes for minimal representation
      // For positive: trim trailing 0x00 bytes, but keep at least one byte,
      //               and keep 0x00 if next byte has MSB set
      // For negative: trim trailing 0xFF bytes, but keep at least one byte,
      //               and keep 0xFF if next byte has MSB clear
      int trimLen = result.length;
      if (value.signum() > 0) {
        while (trimLen > 1 && result[trimLen - 1] == 0
            && (result[trimLen - 2] & 0x80) == 0) {
          trimLen--;
        }
      } else {
        while (trimLen > 1 && result[trimLen - 1] == (byte) 0xFF
            && (result[trimLen - 2] & 0x80) != 0) {
          trimLen--;
        }
      }

      if (trimLen == result.length) {
        return result;
      }
      return Arrays.copyOf(result, trimLen);
    }
  }

  /**
   * Encodes a fixed-size byte array as per-element length-prefixed bytes for {@code [u8; N]}.
   * Canonical SDK encoders use {@code COMPACT_LEN}, so each element length is a compact varint.
   */
  public static void encodeFixedByteArray(NoritoEncoder encoder, byte[] bytes) {
    boolean compact = (encoder.flags() & NoritoHeader.COMPACT_LEN) != 0;
    for (byte b : bytes) {
      encoder.writeLength(1, compact);
      encoder.writeByte(b);
    }
  }

  private static byte[] globalScopePayload() {
    NoritoEncoder encoder = new NoritoEncoder(0);
    UINT32_ADAPTER.encode(encoder, 0L);
    return encoder.toByteArray();
  }

  private static AssetBalanceScopePayload decodeAssetBalanceScopePayload(byte[] payload) {
    final NoritoDecoder decoder =
        new NoritoDecoder(payload, NoritoCodec.DEFAULT_FLAGS);
    final long tag = UINT32_ADAPTER.decode(decoder);
    if (tag == 0L) {
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after global asset scope");
      }
      return AssetBalanceScopePayload.global();
    }
    if (tag == 1L) {
      final byte[] field = decodeSizedRawField(decoder, "dataspace asset scope");
      final NoritoDecoder child = new NoritoDecoder(field, decoder.flags());
      final byte[] idPayload = decodeSizedRawField(child, "dataspace asset scope id");
      if (idPayload.length != 8) {
        throw new IllegalArgumentException("dataspace asset scope must contain a u64");
      }
      final NoritoDecoder idDecoder =
          new NoritoDecoder(idPayload, child.flags());
      final long dataspaceId = idDecoder.readUInt(64);
      if (idDecoder.remaining() != 0) {
        throw new IllegalArgumentException(
            "Trailing bytes after dataspace asset scope id payload");
      }
      if (child.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after dataspace asset scope id");
      }
      if (decoder.remaining() != 0) {
        throw new IllegalArgumentException("Trailing bytes after dataspace asset scope");
      }
      return AssetBalanceScopePayload.dataspace(dataspaceId);
    }
    throw new IllegalArgumentException("Unsupported AssetBalanceScope discriminant: " + tag);
  }

  private static byte[] encodeAssetBalanceScopePayload(AssetBalanceScopePayload scope) {
    if (scope.isGlobal()) {
      return globalScopePayload();
    }
    final NoritoEncoder encoder = new NoritoEncoder(NoritoCodec.DEFAULT_FLAGS);
    UINT32_ADAPTER.encode(encoder, 1L);
    final NoritoEncoder child = encoder.childEncoder();
    writePayloadLength(child, 8);
    child.writeUInt(scope.dataspaceId(), 64);
    final byte[] payload = child.toByteArray();
    writePayloadLength(encoder, payload.length);
    encoder.writeBytes(payload);
    return encoder.toByteArray();
  }

  private static void writePayloadLength(NoritoEncoder encoder, int size) {
    encoder.writeLength(size, (encoder.flags() & NoritoHeader.COMPACT_LEN) != 0);
  }

  private static <T> T decodeSizedTypedField(
      NoritoDecoder decoder, TypeAdapter<T> adapter, String fieldName) {
    final int payloadLength =
        checkedLength(
            decoder.readLength((decoder.flags() & NoritoHeader.COMPACT_LEN) != 0),
            fieldName + " payload");
    final byte[] payload = decoder.readBytes(payloadLength);
    final NoritoDecoder child = new NoritoDecoder(payload, decoder.flags());
    final T value = adapter.decode(child);
    if (child.remaining() != 0) {
      throw new IllegalArgumentException("Trailing bytes after " + fieldName + " payload");
    }
    return value;
  }

  private static byte[] decodeSizedRawField(NoritoDecoder decoder, String fieldName) {
    final int payloadLength =
        checkedLength(
            decoder.readLength((decoder.flags() & NoritoHeader.COMPACT_LEN) != 0),
            fieldName + " payload");
    return decoder.readBytes(payloadLength);
  }

  private static int checkedLength(long length, String fieldName) {
    if (length < 0L) {
      throw new IllegalArgumentException(fieldName + " must be non-negative");
    }
    if (length > Integer.MAX_VALUE) {
      throw new IllegalArgumentException(fieldName + " too large");
    }
    return (int) length;
  }

  private static int requireChainDiscriminant(final int value) {
    if (value < 0 || value > 0xffff) {
      throw new IllegalArgumentException("chainDiscriminant must fit in u16");
    }
    return value;
  }

  private static byte[] decodeFixedByteArray(
      NoritoDecoder decoder, int length, String fieldName) {
    final byte[] out = new byte[length];
    final boolean compact = (decoder.flags() & NoritoHeader.COMPACT_LEN) != 0;
    for (int index = 0; index < length; index++) {
      final long elementLength = decoder.readLength(compact);
      if (elementLength != 1L) {
        throw new IllegalArgumentException(
            fieldName + " element " + index + " must contain exactly one byte");
      }
      out[index] = (byte) decoder.readByte();
    }
    return out;
  }

  private static final class AssetBalanceScopePayload {
    private final boolean global;
    private final long dataspaceId;

    private AssetBalanceScopePayload(boolean global, long dataspaceId) {
      this.global = global;
      this.dataspaceId = dataspaceId;
    }

    static AssetBalanceScopePayload global() {
      return new AssetBalanceScopePayload(true, 0L);
    }

    static AssetBalanceScopePayload dataspace(long dataspaceId) {
      return new AssetBalanceScopePayload(false, dataspaceId);
    }

    boolean isGlobal() {
      return global;
    }

    long dataspaceId() {
      return dataspaceId;
    }
  }
}
