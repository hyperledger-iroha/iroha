import XCTest
import IrohaSwift

final class PaymentQRV1Tests: XCTestCase {
    private struct Fixtures: Decodable {
        struct Valid: Decodable {
            let name: String
            let fields: [String: String]
            let digits: String
        }

        struct Invalid: Decodable {
            let name: String
            let digits: String
        }

        let networkId: NetworkId
        let chainDiscriminant: UInt16
        let accountId: String
        let valid: [Valid]
        let invalid: [Invalid]
    }

    private func fixtures() throws -> Fixtures {
        let root = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath()
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let url = root.appendingPathComponent("fixtures/sdk/payment_qr_v1.json")
        return try JSONDecoder().decode(Fixtures.self, from: Data(contentsOf: url))
    }

    func testSharedPaymentDigitsAndExactUTF8() throws {
        let vectors = try fixtures()
        XCTAssertFalse(vectors.valid.isEmpty)
        for row in vectors.valid {
            let digits = try PaymentQRV1.encode(
                networkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant,
                accountId: vectors.accountId, amount: row.fields["amount"],
                assetDefinitionId: row.fields["assetDefinitionId"], description: row.fields["description"]
            )
            XCTAssertEqual(digits, row.digits, row.name)
            let result = try PaymentQRV1.decode(
                row.digits, expectedNetworkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant
            )
            XCTAssertEqual(result.networkId, vectors.networkId, row.name)
            XCTAssertTrue(result.accountId.utf8.elementsEqual(vectors.accountId.utf8), row.name)
            XCTAssertEqual(result.amount, row.fields["amount"], row.name)
            XCTAssertEqual(result.assetDefinitionId, row.fields["assetDefinitionId"], row.name)
            XCTAssertEqual(
                result.description.map { Data($0.utf8) },
                row.fields["description"].map { Data($0.utf8) }, row.name
            )
        }
    }

    func testRefusesSharedMalformedFramesAndPlainAddresses() throws {
        let vectors = try fixtures()
        XCTAssertFalse(vectors.invalid.isEmpty)
        for row in vectors.invalid {
            XCTAssertThrowsError(try PaymentQRV1.decode(
                row.digits, expectedNetworkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant
            ), row.name)
        }
        XCTAssertThrowsError(try PaymentQRV1.decode(
            vectors.accountId, expectedNetworkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant
        ))
    }

    func testRequiresTrustedNetworkAndCanonicalRecipient() throws {
        let vectors = try fixtures()
        let digits = try XCTUnwrap(vectors.valid.first?.digits)
        let otherNetwork = try NetworkId(bytes: Data(repeating: 1, count: NetworkId.byteCount))
        XCTAssertThrowsError(try PaymentQRV1.decode(
            digits, expectedNetworkId: otherNetwork, chainDiscriminant: vectors.chainDiscriminant
        )) { XCTAssertEqual($0 as? PaymentQRV1.ValidationError, .networkMismatch) }

        let otherPrefix: UInt16 = 65535
        let rendered = try PaymentQRV1.decode(
            digits, expectedNetworkId: vectors.networkId, chainDiscriminant: otherPrefix
        )
        let id = try AccountIdBytes.fromI105(vectors.accountId, expectedDiscriminant: vectors.chainDiscriminant)
        XCTAssertEqual(rendered.accountId, id.toI105(chainDiscriminant: otherPrefix))
        for account in [rendered.accountId, " " + vectors.accountId, id.canonicalHex] {
            XCTAssertThrowsError(try PaymentQRV1.encode(
                networkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant,
                accountId: account, description: "Coffee"
            )) { XCTAssertEqual($0 as? PaymentQRV1.ValidationError, .invalidAccount) }
        }
    }

    func testNumericSentinelAndAllCommitmentClasses() throws {
        let vectors = try fixtures()
        for kind in AccountIdClass.allCases {
            let curve: UInt8 = kind == .singleKey ? 1 : 0
            let id = try AccountIdBytes.parse(
                Data([kind.header, curve]) + Data(repeating: 0xFF, count: AccountIdCommitment.digestLength)
            )
            let recipient = id.toI105(chainDiscriminant: 65535)
            let digits = try PaymentQRV1.encode(
                networkId: vectors.networkId, chainDiscriminant: 65535,
                accountId: recipient, description: "Coffee"
            )
            let result = try PaymentQRV1.decode(
                digits, expectedNetworkId: vectors.networkId, chainDiscriminant: 65535
            )
            XCTAssertEqual(result.accountId, recipient)
        }
    }

    func testRejectsInvalidPaymentInputsBeforeRendering() throws {
        let vectors = try fixtures()
        let asset = try XCTUnwrap(vectors.valid.compactMap { $0.fields["assetDefinitionId"] }.first)
        func encode(amount: String? = nil, definition: String? = nil, text: String? = nil) throws -> String {
            try PaymentQRV1.encode(
                networkId: vectors.networkId, chainDiscriminant: vectors.chainDiscriminant,
                accountId: vectors.accountId, amount: amount, assetDefinitionId: definition, description: text
            )
        }

        XCTAssertThrowsError(try encode())
        XCTAssertThrowsError(try encode(amount: "12.5", text: "Coffee"))
        for amount in ["", "0", "-1", "1e2", "01", "12.50", String(repeating: "9", count: 154)] {
            XCTAssertThrowsError(try encode(amount: amount, definition: asset), amount)
        }
        for invalid in ["", " " + asset, "xor#sora", asset + "#" + vectors.accountId] {
            XCTAssertThrowsError(try encode(definition: invalid), invalid)
        }
        for text in ["", String(repeating: "🍣", count: 33), "\u{00}", "\u{7F}", "\u{9F}", "\u{61C}",
                     "\u{200E}", "\u{200F}", "\u{2028}", "\u{202E}", "\u{2066}", "\u{2069}"] {
            XCTAssertThrowsError(try encode(text: text))
        }
        XCTAssertThrowsError(try encode(
            amount: "1" + String(repeating: "0", count: 153),
            definition: asset,
            text: String(repeating: "\"", count: 128)
        )) { XCTAssertEqual($0 as? PaymentQRV1.ValidationError, .invalidFrame) }
    }
}
