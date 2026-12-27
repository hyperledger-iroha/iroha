import Foundation

/// A payment request to display for review. The checksum detects corruption and
/// provides no evidence of the payee's identity or authorization to transfer.
public struct PaymentQRV1: Equatable, Sendable {
    /// Network matched against the caller's trusted genesis hash.
    public let networkId: NetworkId
    /// Canonical I105 recipient rendered with the configured chain discriminant.
    public let accountId: String
    /// Exact positive Quantity text, if requested.
    public let amount: String?
    /// Canonical Base58 asset definition, required for an amount.
    public let assetDefinitionId: String?
    /// Untrusted, display-only text of up to 128 UTF-8 bytes.
    public let description: String?

    /// Reasons to refuse an invalid payment request.
    public enum ValidationError: Error, Equatable, Sendable {
        case invalidDigits
        case invalidFrame
        case checksumMismatch
        case networkMismatch
        case invalidAccount
        case invalidFields
        case invalidAmount
        case invalidAssetDefinition
        case invalidDescription
    }

    private static let header = Data("IPAY\u{01}".utf8)
    private static let checksumSize = 8
    private static let maxFrameSize = 512

    /// Produce ASCII text for a QR renderer's numeric mode. Both network parameters
    /// come from wallet configuration. At least one payment field must be present.
    public static func encode(
        networkId: NetworkId,
        chainDiscriminant: UInt16,
        accountId: String,
        amount: String? = nil,
        assetDefinitionId: String? = nil,
        description: String? = nil
    ) throws -> String {
        // A six-byte sentinel and 66 three-byte symbols bound every canonical I105.
        guard accountId.utf8.count <= 204,
              let id = try? AccountIdBytes.fromI105(accountId, expectedDiscriminant: chainDiscriminant),
              id.toI105(chainDiscriminant: chainDiscriminant).utf8.elementsEqual(accountId.utf8) else {
            throw ValidationError.invalidAccount
        }
        let fields = Fields(amount: amount, assetDefinitionId: assetDefinitionId, description: description)
        var frame = header
        frame.append(networkId.bytes)
        frame.append(id.bytes)
        frame.append(try fields.canonicalJSON())
        guard frame.count + checksumSize <= maxFrameSize else { throw ValidationError.invalidFrame }
        let checksum = crc64ECMA(frame).littleEndian
        withUnsafeBytes(of: checksum) { frame.append(contentsOf: $0) }
        return pack(frame)
    }

    /// Decode only IPAY V1 digits. The trusted network ID is checked against the
    /// frame. The corresponding discriminant supplies the I105 sentinel locally.
    public static func decode(
        _ digits: String,
        expectedNetworkId: NetworkId,
        chainDiscriminant: UInt16
    ) throws -> Self {
        let frame = try unpack(digits)
        let accountStart = header.count + NetworkId.byteCount
        let fieldsStart = accountStart + AccountIdCommitment.idLength
        guard frame.count > fieldsStart + checksumSize, frame.starts(with: header) else {
            throw ValidationError.invalidFrame
        }
        let body = frame.dropLast(checksumSize)
        let checksum = crc64ECMA(body).littleEndian
        guard withUnsafeBytes(of: checksum, { frame.suffix(checksumSize).elementsEqual($0) }) else {
            throw ValidationError.checksumMismatch
        }
        guard body[header.count..<accountStart] == expectedNetworkId.bytes else {
            throw ValidationError.networkMismatch
        }
        guard let id = try? AccountIdBytes.parse(body[accountStart..<fieldsStart]) else {
            throw ValidationError.invalidAccount
        }
        let json = body[fieldsStart...]
        // Comparing the original bytes also rules out duplicate or extra keys,
        // explicit nulls, alternate escapes, whitespace and reordered fields.
        guard let fields = try? JSONDecoder().decode(Fields.self, from: json),
              try fields.canonicalJSON() == json else { throw ValidationError.invalidFields }
        return Self(
            networkId: expectedNetworkId,
            accountId: id.toI105(chainDiscriminant: chainDiscriminant),
            amount: fields.amount,
            assetDefinitionId: fields.assetDefinitionId,
            description: fields.description
        )
    }

    private struct Fields: Codable {
        let amount: String?
        let assetDefinitionId: String?
        let description: String?

        func canonicalJSON() throws -> Data {
            guard amount != nil || assetDefinitionId != nil || description != nil else {
                throw ValidationError.invalidFields
            }
            if let amount {
                guard assetDefinitionId != nil, amount.utf8.count <= maxFrameSize, amount != "0",
                      (try? KotodamaNumericV1Codec.decodeQuantityJSON(amount)) != nil else {
                    throw ValidationError.invalidAmount
                }
            }
            if let assetDefinitionId {
                guard assetDefinitionId.utf8.count <= maxFrameSize,
                      AssetDefinitionAddress.decode(assetDefinitionId) != nil else {
                    throw ValidationError.invalidAssetDefinition
                }
            }
            if let description {
                guard (1...128).contains(description.utf8.count),
                      description.unicodeScalars.allSatisfy(Self.allowedScalar) else {
                    throw ValidationError.invalidDescription
                }
            }
            let encoder = NoritoJSON.makeEncoder()
            encoder.outputFormatting.insert(.withoutEscapingSlashes)
            return try NoritoJSON(self, encoder: encoder).data
        }

        private static func allowedScalar(_ scalar: Unicode.Scalar) -> Bool {
            switch scalar.value {
            case 0...0x1F, 0x7F...0x9F, 0x61C, 0x200E...0x200F, 0x2028...0x202E, 0x2066...0x2069:
                return false
            default:
                return true
            }
        }
    }

    // Each big-endian UInt16 occupies five digits. A final single byte occupies three.
    private static func pack(_ frame: Data) -> String {
        var digits = [UInt8]()
        digits.reserveCapacity((frame.count * 5 + 1) / 2)
        var bytes = frame.makeIterator()
        while let high = bytes.next() {
            let low = bytes.next()
            var value = low.map { Int(high) * 256 + Int($0) } ?? Int(high)
            let start = digits.count
            digits.append(contentsOf: repeatElement(48, count: low == nil ? 3 : 5))
            for index in (start..<digits.count).reversed() {
                digits[index] += UInt8(value % 10)
                value /= 10
            }
        }
        return String(decoding: digits, as: UTF8.self)
    }

    private static func unpack(_ digits: String) throws -> Data {
        let length = digits.utf8.count
        guard length <= maxFrameSize / 2 * 5, length % 5 == 0 || length % 5 == 3 else {
            throw ValidationError.invalidDigits
        }
        var frame = Data()
        var value = 0
        for (offset, byte) in digits.utf8.enumerated() {
            guard (48...57).contains(byte) else { throw ValidationError.invalidDigits }
            value = value * 10 + Int(byte - 48)
            if offset % 5 == 4 {
                guard value <= 65535 else { throw ValidationError.invalidDigits }
                frame.append(UInt8(value >> 8))
                frame.append(UInt8(value & 255))
                value = 0
            }
        }
        if length % 5 == 3 {
            guard let tail = UInt8(exactly: value) else { throw ValidationError.invalidDigits }
            frame.append(tail)
        }
        return frame
    }
}
