import XCTest
import CryptoKit
@testable import IrohaSwift

/// `X-Iroha-Public-Key` on canonical requests (`specs/account_id_commitment.md` section 6.3),
/// checked against the vectors of Rust's `canonical_request_public_key_header_value` test.
final class ToriiCanonicalPublicKeyHeaderTests: XCTestCase {
    // RFC 8032 section 7.1, TEST 1.
    private let seed = hexData("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
    private let publicKey = hexData("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    private let publicKeyHeader = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="

    func testHeaderValueIsStrictPaddedBase64OfTheUntaggedKey() throws {
        XCTAssertEqual(ToriiCanonicalRequest.headerPublicKey, "X-Iroha-Public-Key")
        XCTAssertEqual(
            ToriiCanonicalRequest.publicKeyHeaderValue(
                hexData("CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03")
            ),
            "zn+kbJ3OfqSxJeLja9tj6jMHPnWQrJKBauHoYbcEiwM="
        )
        XCTAssertEqual(ToriiCanonicalRequest.publicKeyHeaderValue(publicKey), publicKeyHeader)
        // ML-DSA-65 keys (1,952 bytes) need 2,604 characters and ML-DSA-87 keys 3,456.
        for (caseId, length) in [("V3", 2_604), ("V4", 3_456)] {
            let key = try fixtureKey(caseId)
            let header = try XCTUnwrap(ToriiCanonicalRequest.publicKeyHeaderValue(key), caseId)
            XCTAssertEqual(header.count, length, caseId)
            XCTAssertEqual(Data(base64Encoded: header), key, caseId)
        }
    }

    func testHeaderValueIsBoundedAt8258KeyBytes() {
        XCTAssertEqual(ToriiCanonicalRequest.maxPublicKeyBytesV1, 8_258)
        XCTAssertEqual(ToriiCanonicalRequest.maxPublicKeyHeaderCharactersV1, 11_012)
        let longest = ToriiCanonicalRequest.publicKeyHeaderValue(Data(repeating: 0xA7, count: 8_258))
        XCTAssertEqual(longest?.count, 11_012)
        XCTAssertEqual(longest?.contains("\n"), false)
        XCTAssertEqual(longest?.contains("\r"), false)
        XCTAssertNil(ToriiCanonicalRequest.publicKeyHeaderValue(Data(repeating: 1, count: 8_259)))
        XCTAssertNil(ToriiCanonicalRequest.publicKeyHeaderValue(Data()))
    }

    func testHeadersNameTheSigningKeyOutsideTheSignedMessage() throws {
        let url = try XCTUnwrap(URL(string: "https://example.com/v1/test?b=2&a=1"))
        let body = Data("{\"x\":1}".utf8)
        let headers = try ToriiCanonicalRequest.buildHeaders(
            method: "POST",
            url: url,
            body: body,
            accountId: "alice@universal",
            privateKey: seed,
            networkId: TestNetworkIds.canonical,
            timestampMs: 1_700_000_000_000,
            nonce: "swift-public-key-header"
        )
        XCTAssertEqual(
            Set(headers.keys),
            [
                ToriiCanonicalRequest.headerAccount,
                ToriiCanonicalRequest.headerSignature,
                ToriiCanonicalRequest.headerTimestampMs,
                ToriiCanonicalRequest.headerNonce,
                ToriiCanonicalRequest.headerPublicKey,
            ]
        )
        XCTAssertEqual(headers[ToriiCanonicalRequest.headerPublicKey], publicKeyHeader)
        let message = try ToriiCanonicalRequest.signatureMessage(
            networkId: TestNetworkIds.canonical,
            method: "POST",
            url: url,
            body: body,
            timestampMs: 1_700_000_000_000,
            nonce: "swift-public-key-header"
        )
        XCTAssertNil(message.range(of: publicKey))
        XCTAssertNil(message.range(of: Data(publicKeyHeader.utf8)))
        let signature = try XCTUnwrap(
            headers[ToriiCanonicalRequest.headerSignature].flatMap { Data(base64Encoded: $0) }
        )
        let verifier = try Curve25519.Signing.PublicKey(rawRepresentation: publicKey)
        XCTAssertTrue(verifier.isValidSignature(signature, for: message))
    }

    private func fixtureKey(_ caseId: String) throws -> Data {
        var directory = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        while !FileManager.default.fileExists(
            atPath: directory.appendingPathComponent("fixtures/account/id_commitment_vectors.json").path
        ) {
            let parent = directory.deletingLastPathComponent()
            guard parent.path != directory.path else { throw CocoaError(.fileNoSuchFile) }
            directory = parent
        }
        let data = try Data(
            contentsOf: directory.appendingPathComponent("fixtures/account/id_commitment_vectors.json")
        )
        let fixture = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let positives = try XCTUnwrap(fixture["positive"] as? [[String: Any]])
        let entry = try XCTUnwrap(positives.first { $0["case_id"] as? String == caseId })
        let controller = try XCTUnwrap(entry["controller"] as? [String: Any])
        return hexData(try XCTUnwrap(controller["public_key_hex"] as? String))
    }
}

private func hexData(_ hex: String) -> Data {
    guard let data = Data(hexString: hex) else { preconditionFailure("invalid test hex") }
    return data
}
