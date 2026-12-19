import XCTest
@testable import IrohaSwift

/// `AccountIdCodec`, the owner of the Norito `AccountId`: the `Vec<u8>` payload of the 50 ID bytes
/// (`specs/account_id_commitment.md` section 2.3), checked against the section 10 vectors and
/// the section 2.3 worked example. None of it needs the native bridge.
final class AccountIdCodecTests: XCTestCase {
    private let layouts: [NoritoWireLayout] = [.compact, .fixed, .dense]

    func testEveryVectorIsTheCountedFiftyIdBytesInEachLayout() throws {
        for vector in try AccountIdVectors.load().positives {
            let address = try AccountAddress.fromCanonicalBytes(vector.id)
            for layout in layouts {
                let count: Data = layout == .dense ? Data([0x32]) : Data([0x32, 0, 0, 0, 0, 0, 0, 0])
                let encoded = AccountIdCodec.encode(address, layout: layout)
                XCTAssertEqual(encoded, count + vector.id, "\(vector.caseId) \(layout)")
                XCTAssertEqual(try AccountIdCodec.decode(encoded, layout: layout), address, "\(vector.caseId) \(layout)")
                XCTAssertTrue(AccountIdCodec.isCanonical(encoded, layout: layout), "\(vector.caseId) \(layout)")
                XCTAssertFalse(AccountIdCodec.isCanonical(encoded + Data([0]), layout: layout), "\(vector.caseId) \(layout)")
            }
        }
    }

    func testAnyCountOtherThanFiftyGetsTheParserError() throws {
        let id = try AccountIdVectors.load().positive("V1").id
        for layout in layouts {
            for bytes in [Data(), Data(id.dropLast()), id + Data([0])] {
                let payload = NoritoLayoutCodec.encodeBytesVec(bytes, layout: layout)
                XCTAssertThrowsError(try AccountIdCodec.decode(payload, layout: layout)) { error in
                    XCTAssertEqual(error as? AccountAddressError, .invalidLength, "\(bytes.count) \(layout)")
                }
            }
        }
    }

    func testWorkedExampleFramesTheV1IdLikeAnyChild() throws {
        let id = try AccountIdVectors.load().positive("V1").id
        XCTAssertEqual(
            id.hexLowercased(),
            "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10"
        )
        let address = try AccountAddress.fromCanonicalBytes(id)
        let zeros7 = Data(repeating: 0, count: 7)
        let minor0Payload = Data([0x32]) + zeros7 + id
        let densePayload = Data([0x32]) + id
        let expected: [(NoritoWireLayout, payload: Data, field: Data, some: Data, none: Data)] = [
            (.compact, minor0Payload, Data([0x3A]) + minor0Payload, Data([0x3C, 0x01, 0x3A]) + minor0Payload, Data([0x01, 0x00])),
            (.fixed, minor0Payload, Data([0x3A]) + zeros7 + minor0Payload,
             Data([0x43]) + zeros7 + Data([0x01, 0x3A]) + zeros7 + minor0Payload, Data([0x01]) + Data(repeating: 0, count: 8)),
            (.dense, densePayload, Data([0x33]) + densePayload, Data([0x35, 0x01, 0x33]) + densePayload, Data([0x01, 0x00])),
        ]
        for (layout, payload, field, some, none) in expected {
            XCTAssertEqual(AccountIdCodec.encode(address, layout: layout), payload, "\(layout)")
            var fieldWriter = NoritoLayoutWriter(layout: layout)
            fieldWriter.writeField(AccountIdCodec.encode(address, layout: layout))
            XCTAssertEqual(fieldWriter.data, field, "\(layout)")
            for (value, framed) in [(address as AccountAddress?, some), (nil, none)] {
                var optionWriter = NoritoLayoutWriter(layout: layout)
                optionWriter.writeField(NoritoLayoutCodec.encodeOption(value, layout: layout) {
                    AccountIdCodec.encode($0, layout: layout)
                })
                XCTAssertEqual(optionWriter.data, framed, "\(layout) \(value == nil ? "None" : "Some")")
            }
        }
        XCTAssertEqual([UInt8](minor0Payload).count, 58)
        XCTAssertEqual(densePayload.count, 51)
    }

    func testCanonicalNoritoAccountIdIsTheCodecPayload() throws {
        for vector in try AccountIdVectors.load().positives {
            let address = try AccountAddress.fromCanonicalBytes(vector.id)
            XCTAssertEqual(try CanonicalNorito.encodeAccountId(vector.i105Sora), AccountIdCodec.encode(address, layout: .fixed), vector.caseId)
            XCTAssertEqual(try CanonicalNorito.encodeCompactAccountId(vector.i105Sora), AccountIdCodec.encode(address), vector.caseId)
        }
    }

    func testWitnessBindsTheAccountItCommitsTo() throws {
        let vectors = try AccountIdVectors.load()
        let single = vectors.positive("V1")
        let multisig = vectors.positive("V5")
        let singleAccount = try AccountAddress.fromCanonicalBytes(single.id)
        let multisigAccount = try AccountAddress.fromCanonicalBytes(multisig.id)
        let singleWitness = AuthorityWitness.single(algorithm: .ed25519, publicKey: try XCTUnwrap(single.publicKey))
        let multisigWitness = AuthorityWitness.multisig(
            version: 1,
            threshold: try XCTUnwrap(multisig.threshold),
            members: try multisig.members.map {
                let name = $0.algorithm
                return AuthorityWitness.Member(
                    algorithm: try XCTUnwrap(SigningAlgorithm.allCases.first { $0.wireName == name }),
                    publicKey: $0.publicKey,
                    weight: $0.weight
                )
            }
        )

        XCTAssertTrue(AccountIdCodec.binds(singleWitness, account: singleAccount))
        XCTAssertTrue(AccountIdCodec.binds(multisigWitness, account: multisigAccount))
        for layout in layouts {
            XCTAssertTrue(AccountIdCodec.binds(singleWitness, authorityPayload: AccountIdCodec.encode(singleAccount, layout: layout), layout: layout))
            XCTAssertFalse(AccountIdCodec.binds(singleWitness, authorityPayload: AccountIdCodec.encode(multisigAccount, layout: layout), layout: layout))
        }
        // N17: a multisig witness for a single-key authority; N20: RFC 8032 TEST 2's key.
        XCTAssertFalse(AccountIdCodec.binds(multisigWitness, account: singleAccount))
        let test2 = try XCTUnwrap(Data(hexString: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"))
        XCTAssertFalse(AccountIdCodec.binds(.single(algorithm: .ed25519, publicKey: test2), account: singleAccount))
        // N15: members out of canonical order commit to nothing.
        guard case let .multisig(version, threshold, members) = multisigWitness else { return XCTFail() }
        XCTAssertNil(AccountIdCodec.id(of: .multisig(version: version, threshold: threshold, members: members.reversed())))
    }

    func testProtocolAccountHasNoWitness() throws {
        let vectors = try AccountIdVectors.load()
        let protocolAccount = try AccountAddress.fromCanonicalBytes(vectors.positive("V7").id)
        let key = try XCTUnwrap(vectors.positive("V1").publicKey)
        XCTAssertEqual(protocolAccount.accountClass, .protocolAccount)
        XCTAssertNil(protocolAccount.singleKeyAlgorithm)
        XCTAssertFalse(AccountIdCodec.binds(.single(algorithm: .ed25519, publicKey: key), account: protocolAccount))
    }
}

/// The section 10 vectors (`fixtures/account/id_commitment_vectors.json`).
struct AccountIdVectors {
    struct Member {
        let algorithm: String
        let weight: UInt16
        let publicKey: Data
    }

    struct Positive {
        let caseId: String
        let accountClass: String
        let id: Data
        let canonicalHex: String
        let i105Sora: String
        let i105Test: String
        let algorithm: String?
        let publicKey: Data?
        let threshold: UInt16?
        let members: [Member]
        let protocolDomain: Data?
        let protocolFields: [Data]
    }

    struct Negative {
        let caseId: String
        let layer: String
        let outcome: String
        let expectedError: String?
        let inputHex: String?
        let input: String?
        let chainDiscriminant: UInt16?
    }

    let positives: [Positive]
    let negatives: [Negative]

    func positive(_ caseId: String) -> Positive {
        positives.first { $0.caseId == caseId }!
    }

    static func load(file: StaticString = #filePath) throws -> AccountIdVectors {
        let url = URL(fileURLWithPath: "\(file)")
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("fixtures/account/id_commitment_vectors.json")
        return try parse(Data(contentsOf: url))
    }

    static func parse(_ data: Data) throws -> AccountIdVectors {
        struct FixtureError: Error { let message: String }
        func hex(_ value: Any?) throws -> Data {
            guard let text = value as? String, let bytes = Data(hexString: text.hasPrefix("0x") ? String(text.dropFirst(2)) : text) else {
                throw FixtureError(message: "bad hex \(String(describing: value))")
            }
            return bytes
        }
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let positives = root["positive"] as? [[String: Any]],
              let negatives = root["negative"] as? [[String: Any]] else {
            throw FixtureError(message: "fixture root")
        }
        let parsedPositives = try positives.map { entry -> Positive in
            let controller = entry["controller"] as? [String: Any]
            let i105 = entry["i105"] as? [String: String] ?? [:]
            let members = try (controller?["members"] as? [[String: Any]] ?? []).map { member in
                Member(
                    algorithm: member["algorithm"] as? String ?? "",
                    weight: UInt16(member["weight"] as? Int ?? 0),
                    publicKey: try hex(member["public_key_hex"])
                )
            }
            let protocolEntry = entry["protocol"] as? [String: Any]
            return Positive(
                caseId: entry["case_id"] as? String ?? "",
                accountClass: entry["class"] as? String ?? "",
                id: try hex(entry["id_hex"]),
                canonicalHex: entry["canonical_hex"] as? String ?? "",
                i105Sora: i105["sora"] ?? "",
                i105Test: i105["test"] ?? "",
                algorithm: controller?["algorithm"] as? String,
                publicKey: try controller?["public_key_hex"].map { try hex($0) },
                threshold: (controller?["threshold"] as? Int).map(UInt16.init),
                members: members,
                protocolDomain: try protocolEntry?["domain_hex"].map { try hex($0) },
                protocolFields: try (protocolEntry?["fields_hex"] as? [String] ?? []).map { try hex($0) }
            )
        }
        let parsedNegatives = negatives.map { entry in
            Negative(
                caseId: entry["case_id"] as? String ?? "",
                layer: entry["layer"] as? String ?? "",
                outcome: entry["outcome"] as? String ?? "",
                expectedError: entry["expected_error"] as? String,
                inputHex: entry["input_hex"] as? String,
                input: entry["input"] as? String,
                chainDiscriminant: (entry["chain_discriminant"] as? String).flatMap { UInt16($0) }
            )
        }
        return AccountIdVectors(positives: parsedPositives, negatives: parsedNegatives)
    }
}
