import Foundation
import XCTest
@testable import IrohaSwift

/// An I105 literal's sentinel is read as Rust reads it (`account/address/decode.rs`
/// `decode_i105_literal_with_embedded_discriminant`). The payload alphabet starts with the digits
/// 1 to 9, so `n52…` may be chain 5 with a payload that starts with `2`: Rust tries every
/// canonical reading of one to five digits and keeps the one that decodes to an address spelling
/// the literal.
final class I105NumericSentinelTests: XCTestCase {
    private static let discriminants: [UInt16] = [5, 42, 421, 4242]
    /// Single-key secp256k1 AccountId: header `0x04`, curve byte `0x04`.
    private static let secp256k1Prefix = Data([0x04, 0x04])
    /// Under `n4` this literal's payload decodes to `0x00` followed by the account below with a
    /// matching checksum; the header byte `0x00` does not parse, so Rust reads chain 41.
    /// TODO(account-id cutover): both constants spell the retired embedded-controller ID
    /// (`secp256k1Prefix` + key); recraft them for a 50-byte ID with the flip-plan G regeneration.
    /// `testLiteralWithTwoChecksumReadingsIsReadUnderTheOneThatParses` fails until then.
    private static let twoReadingLiteral = "n412QHHｴﾐeUVGﾎQBXﾃ8cｼiﾉﾏｳｸﾊabvｷﾈJﾀ2ﾀxﾙﾆVNDﾂ6ｹtM28FD3Q"
    private static let twoReadingKeyHex = "02c540b8a4eeaa3c32a3240bf42617e5befbf2be970929823b65b72864062fde88"

    func testNumericSentinelBeforeAPayloadThatStartsWithADigit() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "NoritoBridge not available"
        )
        let address = try AccountAddress.fromAccount(publicKey: try vectorPublicKey("V2"), algorithm: "secp256k1")
        let canonical = try address.canonicalBytes()
        XCTAssertEqual(canonical.prefix(2), Self.secp256k1Prefix)
        for discriminant in Self.discriminants {
            let literal = try address.toI105(networkPrefix: discriminant)
            let sentinel = "n\(discriminant)"
            XCTAssertTrue(literal.hasPrefix(sentinel))
            let first = literal[literal.index(literal.startIndex, offsetBy: sentinel.count)]
            XCTAssertTrue(("1"..."9").contains(first), "the payload must start with a digit symbol: \(literal)")

            XCTAssertEqual(try AccountAddress.fromI105(literal).canonicalBytes(), canonical)
            XCTAssertEqual(try AccountAddress.fromI105(literal, expectedPrefix: discriminant).canonicalBytes(), canonical)
            XCTAssertEqual(try AccountAddress.parseEncoded(literal, expectedPrefix: discriminant).canonicalBytes(), canonical)

            let inspected = try AccountAddress.inspectI105NetworkPrefix(literal)
            XCTAssertEqual(inspected.chainDiscriminant, discriminant)
            XCTAssertEqual(inspected.sentinel, sentinel)
            XCTAssertNil(inspected.profileName)
            XCTAssertEqual(
                try AccountAddress.inspectI105NetworkPrefix(literal, expectedPrefix: discriminant).chainDiscriminant,
                discriminant
            )

            // The chain a greedy reading of the sentinel digits would report.
            let greedyText = literal.dropFirst().prefix(sentinel.count)
            let greedy = try XCTUnwrap(UInt16(String(greedyText)))
            XCTAssertThrowsError(try AccountAddress.fromI105(literal, expectedPrefix: greedy)) { error in
                XCTAssertEqual(
                    error as? AccountAddressError,
                    .unexpectedNetworkPrefix(expected: greedy, found: discriminant)
                )
            }
            XCTAssertThrowsError(try AccountAddress.inspectI105NetworkPrefix(literal, expectedPrefix: greedy)) { error in
                XCTAssertEqual(
                    error as? AccountAddressError,
                    .unexpectedNetworkPrefix(expected: greedy, found: discriminant)
                )
            }
        }
    }

    func testLiteralWithTwoChecksumReadingsIsReadUnderTheOneThatParses() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "NoritoBridge not available"
        )
        let account = Self.secp256k1Prefix + (try hex(Self.twoReadingKeyHex))
        let decoded = try AccountAddress.fromI105(Self.twoReadingLiteral)
        XCTAssertEqual(try decoded.canonicalBytes(), account)
        XCTAssertEqual(try decoded.toI105(networkPrefix: 41), Self.twoReadingLiteral)
        let inspected = try AccountAddress.inspectI105NetworkPrefix(Self.twoReadingLiteral)
        XCTAssertEqual(inspected.chainDiscriminant, 41)
        XCTAssertEqual(inspected.sentinel, "n41")
    }

    func testSentinelThatIsNotCanonicalIsRefused() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "NoritoBridge not available"
        )
        let address = try AccountAddress.fromAccount(publicKey: try vectorPublicKey("V2"), algorithm: "secp256k1")
        let payload = String(try address.toI105(networkPrefix: 5).dropFirst(2))
        for sentinel in ["n05", "n0", "n753", "n369", "n65536", "n123456", "x"] {
            let literal = sentinel + payload
            XCTAssertThrowsError(try AccountAddress.fromI105(literal), literal)
            XCTAssertThrowsError(try AccountAddress.inspectI105NetworkPrefix(literal), literal)
        }
    }

    func testEveryRustAddressVectorKeepsItsChain() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "NoritoBridge not available"
        )
        let fixture = try loadJSON("fixtures/account/address_vectors.json")
        let cases = try XCTUnwrap((fixture["cases"] as? [String: Any])?["positive"] as? [[String: Any]])
        XCTAssertFalse(cases.isEmpty)
        for vector in cases {
            let encodings = try XCTUnwrap(vector["encodings"] as? [String: Any])
            let i105 = try XCTUnwrap(encodings["i105"] as? [String: Any])
            let literal = try XCTUnwrap(i105["string"] as? String)
            let prefix = try XCTUnwrap((i105["prefix"] as? NSNumber)?.uint16Value)
            XCTAssertEqual(try AccountAddress.inspectI105NetworkPrefix(literal).chainDiscriminant, prefix, literal)
            let canonicalHex = try XCTUnwrap(encodings["canonical_hex"] as? String)
            XCTAssertEqual(try AccountAddress.fromI105(literal, expectedPrefix: prefix).canonicalHex(), canonicalHex.lowercased())
        }
    }

    private func vectorPublicKey(_ caseId: String) throws -> Data {
        let fixture = try loadJSON("fixtures/account/id_commitment_vectors.json")
        let positive = try XCTUnwrap(fixture["positive"] as? [[String: Any]])
        let vector = try XCTUnwrap(positive.first { $0["case_id"] as? String == caseId })
        let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
        return try hex(try XCTUnwrap(controller["public_key_hex"] as? String))
    }

    private func loadJSON(_ path: String) throws -> [String: Any] {
        var directory = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent()
        while !FileManager.default.fileExists(atPath: directory.appendingPathComponent(path).path) {
            let parent = directory.deletingLastPathComponent()
            guard parent.path != directory.path else { throw CocoaError(.fileNoSuchFile) }
            directory = parent
        }
        let data = try Data(contentsOf: directory.appendingPathComponent(path))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func hex(_ text: String) throws -> Data {
        let digits = Array((text.hasPrefix("0x") ? String(text.dropFirst(2)) : text).utf8)
        guard digits.count % 2 == 0 else { throw CocoaError(.coderInvalidValue) }
        return Data(try stride(from: 0, to: digits.count, by: 2).map { offset in
            guard let byte = UInt8(String(decoding: digits[offset..<offset + 2], as: UTF8.self), radix: 16) else {
                throw CocoaError(.coderInvalidValue)
            }
            return byte
        })
    }
}
