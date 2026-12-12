import XCTest
@testable import IrohaSwift

final class AccountAddressFixtureTests: XCTestCase {
    func testPositiveVectorsRoundTrip() throws {
        let vectors = try AccountAddressVectors.load()
        for vector in vectors.cases.positive {
            try assertPositive(vector)
        }
    }

    func testNegativeVectorsReject() throws {
        let vectors = try AccountAddressVectors.load()
        for vector in vectors.cases.negative {
            assertNegative(vector)
        }
    }

    // MARK: - Helpers

    private func assertPositive(_ vector: AccountAddressPositiveCase) throws {
        let address = try AccountAddress.fromI105(vector.encodings.i105.string,
                                                  expectedPrefix: vector.encodings.i105.prefix)
        XCTAssertEqual(
            try address.canonicalHex().lowercased(),
            vector.encodings.canonicalHex.lowercased(),
            "\(vector.caseId): canonical hex mismatch"
        )

        let i105 = try address.toI105(networkPrefix: vector.encodings.i105.prefix)
        XCTAssertEqual(i105, vector.encodings.i105.string, "\(vector.caseId): i105 mismatch")

        // Parse entry points should lead back to the same canonical bytes.
        let parsedI105 = try AccountAddress.parseEncoded(vector.encodings.i105.string,
                                                     expectedPrefix: vector.encodings.i105.prefix)
        XCTAssertEqual(
            try parsedI105.canonicalHex(),
            try address.canonicalHex(),
            "\(vector.caseId): i105 parse canonical mismatch"
        )

        XCTAssertThrowsError(try AccountAddress.parseEncoded(vector.encodings.canonicalHex)) { error in
            XCTAssertEqual(error as? AccountAddressError, .unsupportedAddressFormat, "\(vector.caseId): canonical hex parse should be rejected")
        }

        // The ID holds no key or policy: the fixture's controller must commit to it.
        if let controller = vector.controller {
            try assertControllerCommits(controller, to: address, caseId: vector.caseId)
        }
    }

    private func assertControllerCommits(
        _ controller: AccountAddressPositiveCase.Controller,
        to address: AccountAddress,
        caseId: String
    ) throws {
        func algorithm(_ name: String) throws -> SigningAlgorithm {
            try XCTUnwrap(SigningAlgorithm.allCases.first { $0.wireName == name.lowercased() }, "\(caseId): \(name)")
        }
        switch controller.kind {
        case "single":
            let curve = try XCTUnwrap(controller.curve, "\(caseId): missing curve")
            let key = try XCTUnwrap(Data(hexString: try XCTUnwrap(controller.publicKeyHex)), "\(caseId): key hex")
            XCTAssertEqual(
                try AccountAddress.fromAdmittedKey(key, algorithm: try algorithm(curve).wireName),
                address,
                "\(caseId): single key does not commit to the ID"
            )
            XCTAssertEqual(address.singleKeyAlgorithm, try algorithm(curve), "\(caseId): curve byte")
        case "multisig":
            let builder = MultisigPolicyBuilder()
                .setVersion(try XCTUnwrap(controller.version, "\(caseId): missing version"))
                .setThreshold(try XCTUnwrap(controller.threshold, "\(caseId): missing threshold"))
            for member in controller.members {
                builder.addMember(
                    algorithm: try algorithm(member.curve),
                    weight: member.weight,
                    publicKey: try XCTUnwrap(Data(hexString: member.publicKeyHex), "\(caseId): member key hex")
                )
            }
            let built = try builder.buildValidated { _, _ in }
            XCTAssertEqual(built.address, address, "\(caseId): policy does not commit to the ID")
            // TODO(account-id cutover, phase 4): the CTAP2 policy encoding goes (spec section 6.10).
            if let ctap2 = controller.ctap2CborHex {
                XCTAssertEqual(built.policy.ctap2Cbor.hexLowercased(), ctap2.lowercased().replacingOccurrences(of: "0x", with: ""),
                               "\(caseId): multisig CTAP2 mismatch")
            }
            if let digest = controller.digestBlake2b256Hex {
                XCTAssertEqual(built.policy.digestBlake2b256.hexLowercased(), digest.lowercased().replacingOccurrences(of: "0x", with: ""),
                               "\(caseId): multisig digest mismatch")
            }
        default:
            XCTFail("\(caseId): unknown controller kind \(controller.kind)")
        }
    }

    private func assertNegative(_ vector: AccountAddressNegativeCase) {
        let expectedPrefix = vector.expectedPrefix
        XCTAssertThrowsError(try AccountAddress.parseEncoded(vector.input, expectedPrefix: expectedPrefix)) { error in
            guard let addressError = error as? AccountAddressError else {
                return XCTFail("\(vector.caseId): expected AccountAddressError, got \(error)")
            }
            if vector.format == "canonical_hex" {
                XCTAssertEqual(addressError, .unsupportedAddressFormat, "\(vector.caseId): canonical hex parser must reject non-canonical format")
                return
            }
            let expectedCode = vector.expectedError.code
            XCTAssertEqual(addressError.code, expectedCode, "\(vector.caseId): error code mismatch")
        }
    }
}

// MARK: - Fixture decoding

private struct AccountAddressVectors: Decodable {
    struct Cases: Decodable {
        let negative: [AccountAddressNegativeCase]
        let positive: [AccountAddressPositiveCase]
    }

    let cases: Cases

    static func load() throws -> AccountAddressVectors {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AccountAddressFixtureTests.swift
            .deletingLastPathComponent() // IrohaSwiftTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // IrohaSwift package root
        let url = root.appendingPathComponent("fixtures/account/address_vectors.json")
        let data = try Data(contentsOf: url)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(AccountAddressVectors.self, from: data)
    }
}

private struct AccountAddressNegativeCase: Decodable {
    struct ExpectedError: Decodable {
        let kind: String
        let expected: UInt16?
        let found: UInt16?

        var code: String {
            switch kind {
            case "ChecksumMismatch":
                return AccountAddressError.checksumMismatch.code
            case "InvalidI105Char":
                return AccountAddressError.invalidI105Char("0").code
            case "UnexpectedNetworkPrefix":
                return AccountAddressError.unexpectedNetworkPrefix(expected: expected ?? 0, found: found ?? 0).code
            case "InvalidLength":
                return AccountAddressError.invalidLength.code
            case "UnsupportedAddressFormat":
                return AccountAddressError.unsupportedAddressFormat.code
            default:
                return kind
            }
        }
    }

    let caseId: String
    let expectedError: ExpectedError
    let expectedPrefix: UInt16?
    let format: String
    let input: String
}

private struct AccountAddressPositiveCase: Decodable {
    struct Controller: Decodable {
        struct Member: Decodable {
            let curve: String
            let publicKeyHex: String
            let publicKeyMultihash: String
            let publicKeyPrefixed: String
            let weight: UInt16
        }

        let curve: String?
        let kind: String
        let publicKeyHex: String?
        let publicKeyMultihash: String?
        let publicKeyPrefixed: String?
        let members: [Member]
        let threshold: UInt16?
        let version: UInt8?
        let ctap2CborHex: String?
        let digestBlake2b256Hex: String?

        private enum CodingKeys: String, CodingKey {
            case curve
            case kind
            case publicKeyHex
            case publicKeyMultihash
            case publicKeyPrefixed
            case members
            case threshold
            case version
            case ctap2CborHex
            case digestBlake2B256Hex
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            curve = try container.decodeIfPresent(String.self, forKey: .curve)
            kind = try container.decode(String.self, forKey: .kind)
            publicKeyHex = try container.decodeIfPresent(String.self, forKey: .publicKeyHex)
            publicKeyMultihash = try container.decodeIfPresent(String.self, forKey: .publicKeyMultihash)
            publicKeyPrefixed = try container.decodeIfPresent(String.self, forKey: .publicKeyPrefixed)
            members = try container.decodeIfPresent([Member].self, forKey: .members) ?? []
            threshold = try container.decodeIfPresent(UInt16.self, forKey: .threshold)
            version = try container.decodeIfPresent(UInt8.self, forKey: .version)
            ctap2CborHex = try container.decodeIfPresent(String.self, forKey: .ctap2CborHex)
            digestBlake2b256Hex = try container.decodeIfPresent(String.self, forKey: .digestBlake2B256Hex)
        }
    }

    struct Encodings: Decodable {
        struct I105: Decodable {
            let prefix: UInt16
            let string: String
        }

        let canonicalHex: String
        let i105: I105

        private enum CodingKeys: String, CodingKey {
            case canonicalHex
            case i105
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            canonicalHex = try container.decode(String.self, forKey: .canonicalHex)
            i105 = try container.decode(I105.self, forKey: .i105)
        }
    }

    let caseId: String
    let category: String
    let controller: Controller?
    let encodings: Encodings
}
