import Foundation

/// Canonical scalar and public-key admission used by active Torii clients.
enum ToriiCanonicalWire {
    private struct BlsNormalPeerId {
        let literal: String
        let compressedKey: Data

        var orderingKey: Data {
            var bytes = Data([SigningAlgorithm.blsNormal.noritoDiscriminant])
            bytes.append(compressedKey)
            return bytes
        }
    }

    private static let blsKeyAdmissionMessage =
        Data("iroha:bls-normal-key-admission:v1".utf8)
    /// A valid compressed BLS-Normal signature used only to make the native
    /// bridge parse candidate public keys. Verification is intentionally
    /// performed with a key unrelated to this deterministic signing key;
    /// either Boolean result proves that both curve points passed the same
    /// parser used by Rust production.
    private static let blsKeyAdmissionSignature = Data(
        hexString:
            "93E02B6052719F607DACD3A088274F65596BD0D09920B61AB5DA61BBDC7F5049"
            + "334CF11213945D57E5AC7D055D042B7E024AA2B2F08F0A91260805272DC51051"
            + "C6E47AD4FA403B02B4510B647AE3D1770BAC0326A805BBEFD48056C8C121BDB8"
    )!
    private static let blsNormalPeerCache: NSCache<NSString, NSData> = {
        let cache = NSCache<NSString, NSData>()
        cache.countLimit = 512
        return cache
    }()

    static func isAsciiHex(_ character: Character, uppercaseOnly: Bool = false) -> Bool {
        if character >= "0" && character <= "9" {
            return true
        }
        if character >= "A" && character <= "F" {
            return true
        }
        return !uppercaseOnly && character >= "a" && character <= "f"
    }

    static func exactHex<K: CodingKey>(
        _ value: String,
        bytes: Int,
        key: K,
        container: KeyedDecodingContainer<K>,
        field: String,
        uppercaseOnly: Bool = false
    ) throws -> String {
        guard value.count == bytes * 2,
              value.allSatisfy({ isAsciiHex($0, uppercaseOnly: uppercaseOnly) }) else {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "\(field) must be exactly \(bytes) bytes of hex."
            )
        }
        return value
    }

    static func isCanonicalHash(_ value: String) -> Bool {
        ToriiCanonicalHashLiteral.normalizedHex(from: value) != nil
    }

    static func isCanonicalUnsignedDecimal(_ value: String, allowFraction: Bool) -> Bool {
        let parts = value.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        guard !parts.isEmpty, parts.count <= (allowFraction ? 2 : 1) else { return false }
        let integer = parts[0]
        guard !integer.isEmpty,
              integer.allSatisfy({ $0 >= "0" && $0 <= "9" }),
              integer == "0" || integer.first != "0" else { return false }
        if parts.count == 2 {
            let fraction = parts[1]
            return !fraction.isEmpty && fraction.allSatisfy { $0 >= "0" && $0 <= "9" }
        }
        return true
    }

    static func unsignedDecimal<K: CodingKey>(
        _ value: String,
        key: K,
        container: KeyedDecodingContainer<K>,
        field: String,
        allowFraction: Bool = true
    ) throws -> String {
        guard isCanonicalUnsignedDecimal(value, allowFraction: allowFraction) else {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "\(field) must be a canonical unsigned decimal string."
            )
        }
        return value
    }

    static func quantity<K: CodingKey>(
        _ value: String,
        key: K,
        container: KeyedDecodingContainer<K>,
        field: String
    ) throws -> String {
        do {
            return try KotodamaNumericV1Codec.decodeQuantityJSON(value).canonicalString
        } catch {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "\(field) must be a canonical non-negative Kotodama V1 Quantity string."
            )
        }
    }

    static func u128<K: CodingKey>(
        _ value: String,
        key: K,
        container: KeyedDecodingContainer<K>,
        field: String
    ) throws -> String {
        let canonical = try unsignedDecimal(
            value,
            key: key,
            container: container,
            field: field,
            allowFraction: false
        )
        guard SccpUInt128.parse(canonical) != nil else {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "\(field) exceeds u128::MAX."
            )
        }
        return canonical
    }

    static func nonEmpty<K: CodingKey>(
        _ value: String,
        key: K,
        container: KeyedDecodingContainer<K>,
        field: String
    ) throws -> String {
        guard !value.isEmpty, value.trimmingCharacters(in: .whitespacesAndNewlines) == value else {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "\(field) must be a non-empty exact string."
            )
        }
        return value
    }

    private static func parseBlsNormalPeerId(_ value: String) -> BlsNormalPeerId? {
        let bare: String
        if value.hasPrefix("bls_normal:") {
            bare = String(value.dropFirst("bls_normal:".count))
        } else {
            bare = value
        }
        guard value.trimmingCharacters(in: .whitespacesAndNewlines) == value,
              bare.count == 102,
              bare.hasPrefix("ea0130")
        else {
            return nil
        }
        if let cached = blsNormalPeerCache.object(forKey: bare as NSString) {
            return BlsNormalPeerId(literal: bare, compressedKey: cached as Data)
        }
        let payloadStart = bare.index(bare.startIndex, offsetBy: 6)
        let payloadHex = String(bare[payloadStart...])
        guard payloadHex.count == 96,
              payloadHex.allSatisfy({ isAsciiHex($0, uppercaseOnly: true) }),
              let compressedKey = Data(hexString: payloadHex),
              compressedKey.count == 48,
              NoritoNativeBridge.shared.verifyDetached(
                  algorithm: .blsNormal,
                  publicKey: compressedKey,
                  message: blsKeyAdmissionMessage,
                  signature: blsKeyAdmissionSignature
              ) != nil
        else {
            return nil
        }
        blsNormalPeerCache.setObject(compressedKey as NSData, forKey: bare as NSString)
        return BlsNormalPeerId(literal: bare, compressedKey: compressedKey)
    }

    static func isCanonicalBlsNormalPeerId(_ value: String) -> Bool {
        parseBlsNormalPeerId(value) != nil
    }

    private static let mlDsa65PeerIdPrefix = Array("ml-dsa:".utf8)
    /// Multicodec `0xee` and the 1952-byte payload length as lowercase LEB128 hex.
    private static let mlDsa65PeerIdHeader = Array("ee01a00f".utf8)
    private static let mlDsa65PublicKeyBytes = 1_952

    /// Whether `value` is a canonical ML-DSA-65 public-key literal: the multihash header
    /// in lowercase hex, then the nonzero 1952-byte key in uppercase hex, optionally behind
    /// the `ml-dsa:` algorithm prefix (`crates/iroha_crypto/src/multihash.rs`). ML-DSA keys
    /// have no subgroup to check; the native verifier decodes the key itself.
    static func isCanonicalMlDsa65PeerId(_ value: String) -> Bool {
        let bareLength = mlDsa65PeerIdHeader.count + 2 * mlDsa65PublicKeyBytes
        guard value.utf8.count <= mlDsa65PeerIdPrefix.count + bareLength else { return false }
        var literal = Array(value.utf8)[...]
        if literal.starts(with: mlDsa65PeerIdPrefix) {
            literal = literal.dropFirst(mlDsa65PeerIdPrefix.count)
        }
        guard literal.count == bareLength, literal.starts(with: mlDsa65PeerIdHeader) else {
            return false
        }
        var nonzero = false
        for digit in literal.dropFirst(mlDsa65PeerIdHeader.count) {
            switch digit {
            case UInt8(ascii: "0"):
                continue
            case UInt8(ascii: "1")...UInt8(ascii: "9"), UInt8(ascii: "A")...UInt8(ascii: "F"):
                nonzero = true
            default:
                return false
            }
        }
        return nonzero
    }

}
