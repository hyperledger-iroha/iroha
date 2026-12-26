import Foundation

/// Canonical AccountId DATA. Only Native review authenticates its binding to a signed Request.
///
/// The original is the complete Norito frame of the `AccountId` (`norito::encode_canonical`):
/// the 40-byte header with flags `0x00`, since a bare `AccountId` writes no per-value length
/// prefix, then the 58-byte payload; 98 bytes for every account
/// (`specs/account_id_commitment.md` section 2.3).
public enum KagemushaWalletAccountOriginalV1 {
    public static let maximumBytes = 4_096
    private static let schema = "iroha_data_model::account::model::AccountId"

    public static func encode(_ accountID: String) throws -> Data {
        let account = try AccountAddress.fromI105(accountID)
        let payload = AccountIdCodec.encode(account)
        guard payload.count <= maximumBytes - NoritoHeader.encodedLength else {
            throw KagemushaWalletErrorV1.invalidInput
        }
        return noritoEncode(typeName: schema, payload: payload, flags: 0)
    }

    /// Render only under the application's independently selected network discriminant.
    public static func decode(_ original: Data, chainDiscriminant: UInt16) throws -> String {
        guard (NoritoHeader.encodedLength...maximumBytes).contains(original.count),
              let frame = noritoDecodeFrame(original), frame.paddingLength == 0,
              frame.header.schema == noritoSchemaHash(forTypeName: schema),
              frame.header.compression == .none, frame.header.flags == 0 else {
            throw KagemushaWalletErrorV1.invalidInput
        }
        let account = try AccountIdCodec.decode(frame.payload)
        let literal = try account.toI105(chainDiscriminant: chainDiscriminant)
        guard try encode(literal) == original else { throw KagemushaWalletErrorV1.invalidInput }
        return literal
    }
}
