import XCTest
@testable import IrohaSwift

/// Checks the account ID commitment against the normative vectors of
/// `specs/account_id_commitment.md` section 10 (`fixtures/account/id_commitment_vectors.json`).
final class AccountIdCommitmentTests: XCTestCase {
    private var fixture: [String: Any] = [:]
    private var positives: [[String: Any]] = []
    private var negatives: [[String: Any]] = []
    private var discriminants: [String: Any] = [:]

    override func setUpWithError() throws {
        fixture = try Self.loadFixture()
        positives = try XCTUnwrap(fixture["positive"] as? [[String: Any]])
        negatives = try XCTUnwrap(fixture["negative"] as? [[String: Any]])
        let layout = try XCTUnwrap(fixture["layout"] as? [String: Any])
        discriminants = try XCTUnwrap(layout["chain_discriminants"] as? [String: Any])
    }

    func testCommitmentParametersMatchTheFixture() throws {
        let commitment = try XCTUnwrap(fixture["commitment"] as? [String: Any])
        XCTAssertEqual(commitment["function"] as? String, "blake2b")
        XCTAssertEqual(commitment["digest_len"] as? Int, AccountIdCommitment.digestLength)
        XCTAssertEqual(commitment["key_len"] as? Int, 0)
        XCTAssertEqual(commitment["personalization_ascii"] as? String, "iroha:acct:id:v1")
        XCTAssertEqual(try hex(commitment["personalization_hex"]), AccountIdCommitment.personalization)
        XCTAssertEqual(try hex(commitment["salt_hex"]), Data(count: 16))
        for check in try XCTUnwrap(commitment["check_values"] as? [[String: Any]]) {
            let input = try hex(check["input_hex"])
            let expected = try hex(check["digest_hex"])
            switch check["digest_len"] as? Int {
            case 48:
                XCTAssertEqual(Blake2b.hash384(input, personal: AccountIdCommitment.personalization), expected)
                XCTAssertEqual(AccountIdCommitment.digest(input), expected)
            case 32:
                XCTAssertEqual(Blake2b.hash256(input, personal: AccountIdCommitment.personalization), expected)
                XCTAssertNotEqual(AccountIdCommitment.digest(input).prefix(32), expected)
            default:
                XCTFail("unexpected check value length")
            }
        }
        let layout = try XCTUnwrap(fixture["layout"] as? [String: Any])
        XCTAssertEqual(layout["id_len"] as? Int, AccountIdCommitment.idLength)
        let headers = try XCTUnwrap(layout["headers"] as? [String: Any])
        XCTAssertEqual(headers["single"] as? Int, Int(AccountIdClass.singleKey.header))
        XCTAssertEqual(headers["multisig"] as? Int, Int(AccountIdClass.multisig.header))
        XCTAssertEqual(headers["protocol"] as? Int, Int(AccountIdClass.protocolAccount.header))
    }

    func testCurveIdentifiersFollowTheTableAndNeverTheWireTag() throws {
        let algorithms = try XCTUnwrap(fixture["algorithms"] as? [[String: Any]])
        XCTAssertEqual(algorithms.count, 13)
        for entry in algorithms {
            let name = try XCTUnwrap(entry["algorithm"] as? String)
            let curve = try XCTUnwrap(entry["curve_id"] as? Int)
            XCTAssertEqual(AccountIdCommitment.curveId(forAlgorithm: name).map(Int.init), curve, name)
            XCTAssertEqual(AccountIdCommitment.algorithm(forCurveId: UInt8(curve)), name)
            XCTAssertNotEqual(entry["public_key_wire_tag"] as? Int, curve, name)
        }
        XCTAssertNil(AccountIdCommitment.algorithm(forCurveId: 0))
        XCTAssertNil(AccountIdCommitment.algorithm(forCurveId: 6))
        XCTAssertNil(AccountIdCommitment.curveId(forAlgorithm: "Ed25519"))
    }

    func testEveryPositiveVectorReproducesItsPreimageIdAndLiterals() throws {
        XCTAssertEqual(positives.count, 10)
        for vector in positives {
            let caseId = try XCTUnwrap(vector["case_id"] as? String)
            let preimage = try preimageOf(vector)
            XCTAssertEqual(preimage, try hex(vector["preimage_hex"]), caseId)
            XCTAssertEqual(preimage.count, vector["preimage_len"] as? Int, caseId)
            XCTAssertEqual(Blake2b.hash256(preimage), try hex(vector["preimage_blake2b256_hex"]), caseId)

            let expected = try hex(vector["id_hex"])
            let id = try idOf(vector)
            XCTAssertEqual(id.bytes, expected, caseId)
            XCTAssertEqual(AccountIdCommitment.digest(preimage), expected.suffix(48), caseId)
            XCTAssertEqual(id.digest, Data(expected.suffix(48)), caseId)
            XCTAssertEqual(id.canonicalHex, vector["canonical_hex"] as? String, caseId)
            XCTAssertEqual(try AccountIdBytes.parse(expected), id, caseId)
            XCTAssertEqual(try AccountIdBytes.fromCanonicalHex(try XCTUnwrap(vector["canonical_hex"] as? String)), id)
            XCTAssertEqual(className(id.accountClass), vector["class"] as? String, caseId)
            if id.accountClass == .singleKey {
                let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
                XCTAssertEqual(id.curveId.map(Int.init), controller["curve_id"] as? Int, caseId)
                XCTAssertEqual(id.singleKeyAlgorithm, controller["algorithm"] as? String, caseId)
            } else {
                XCTAssertNil(id.curveId, caseId)
                XCTAssertNil(id.singleKeyAlgorithm, caseId)
            }

            let literals = try XCTUnwrap(vector["i105"] as? [String: String])
            XCTAssertEqual(Set(literals.keys), ["sora", "test"])
            for (sentinel, literal) in literals {
                let discriminant = UInt16(try XCTUnwrap(discriminants[sentinel] as? Int))
                XCTAssertEqual(id.toI105(chainDiscriminant: discriminant), literal, "\(caseId) \(sentinel)")
                XCTAssertEqual(try AccountIdBytes.fromI105(literal, expectedDiscriminant: discriminant), id)
                XCTAssertEqual(try AccountIdBytes.fromI105(literal), id)
                XCTAssertEqual(literal.unicodeScalars.count, vector["i105_chars"] as? Int, caseId)
                XCTAssertEqual(literal.utf8.count, vector["i105_utf8_bytes"] as? Int, caseId)
            }
        }
    }

    func testMultisigMembersAreHashedOnlyInCanonicalOrder() throws {
        let v8 = try XCTUnwrap(positives.first { $0["case_id"] as? String == "V8" })
        let controller = try XCTUnwrap(v8["controller"] as? [String: Any])
        let canonical = try membersOf(controller)
        let threshold = UInt16(try XCTUnwrap(controller["threshold"] as? Int))
        XCTAssertEqual(AccountIdCommitment.canonicalMembers(canonical.reversed()), canonical)
        let forbidden = try XCTUnwrap(negatives.first { $0["case_id"] as? String == "N15" })
        let witness = try XCTUnwrap(forbidden["witness"] as? [String: Any])
        let order = try XCTUnwrap(witness["member_order"] as? [String])
        let wireTagOrder = order.compactMap { name in canonical.first { $0.algorithm == name } }
        XCTAssertEqual(wireTagOrder.count, canonical.count)
        XCTAssertThrowsError(try AccountIdBytes.multisig(version: 1, threshold: threshold, members: wireTagOrder)) {
            XCTAssertEqual($0 as? AccountIdCommitmentInputError, .nonCanonicalMemberOrder)
        }
        XCTAssertThrowsError(
            try AccountIdCommitment.multisigPreimage(version: 1, threshold: threshold, members: canonical + [canonical[3]])
        ) { XCTAssertEqual($0 as? AccountIdCommitmentInputError, .nonCanonicalMemberOrder) }
        XCTAssertThrowsError(try AccountIdBytes.multisig(version: 2, threshold: threshold, members: canonical))
        XCTAssertThrowsError(try AccountIdBytes.multisig(version: 1, threshold: 0, members: canonical))
        XCTAssertThrowsError(try AccountIdBytes.multisig(version: 1, threshold: 6, members: canonical))
        XCTAssertNotEqual(
            try AccountIdBytes.parse(try hex(forbidden["forbidden_id_hex"])),
            try AccountIdBytes.multisig(version: 1, threshold: threshold, members: canonical)
        )
    }

    func testEveryNegativeVectorOfTheParserTextAndHexLayersFailsWithItsCode() throws {
        XCTAssertEqual(negatives.count, 22)
        var checked: Set<String> = []
        for vector in negatives {
            let caseId = try XCTUnwrap(vector["case_id"] as? String)
            switch vector["layer"] as? String {
            case "id_bytes":
                let input = try hex(vector["input_hex"])
                if vector["outcome"] as? String == "parses" {
                    let parsed = try AccountIdBytes.parse(input)
                    let expected = try XCTUnwrap(vector["parsed"] as? [String: Any])
                    XCTAssertEqual(className(parsed.accountClass), expected["class"] as? String, caseId)
                    XCTAssertEqual(parsed.curveId.map(Int.init), expected["curve_id"] as? Int, caseId)
                    try assertWitnessDoesNotBind(vector["admission"] as? [String: Any], authority: parsed)
                } else {
                    try assertCode(vector) { _ = try AccountIdBytes.parse(input) }
                }
                checked.insert(caseId)
            case "i105":
                let literal = try XCTUnwrap(vector["input"] as? String)
                let discriminant = UInt16(try XCTUnwrap(vector["chain_discriminant"] as? Int))
                try assertCode(vector) { _ = try AccountIdBytes.fromI105(literal, expectedDiscriminant: discriminant) }
                checked.insert(caseId)
            case "hex":
                let text = try XCTUnwrap(vector["input"] as? String)
                try assertCode(vector) { _ = try AccountIdBytes.fromCanonicalHex(text) }
                checked.insert(caseId)
            case "admission":
                // Admission steps (W1 to W4) belong to the node. The SDK's share is that the ID
                // it computes from a mismatching witness never equals the authority.
                if vector["expected_error"] as? String == "AuthorityWitnessMismatch" {
                    try assertWitnessDoesNotBind(vector, authority: try AccountIdBytes.parse(try authorityBytes(vector)))
                }
            default:
                XCTFail("unknown layer in \(caseId)")
            }
        }
        XCTAssertEqual(
            checked,
            ["N1", "N2a", "N2b", "N3", "N4", "N5", "N6", "N7", "N8", "N9", "N10", "N11", "N12", "N13", "N14", "N21"]
        )
    }

    func testParserAndHexDecoderFollowTheSection23Order() throws {
        let v1 = try hex(positives[0]["id_hex"])
        func code(_ bytes: [UInt8]) -> String? {
            do {
                _ = try AccountIdBytes.parse(Data(bytes))
                return nil
            } catch {
                return (error as? AccountIdCommitmentError)?.code
            }
        }
        XCTAssertEqual(code([]), "ERR_INVALID_LENGTH")
        XCTAssertEqual(code([0x3F]), "ERR_UNEXPECTED_EXTENSION_FLAG")
        XCTAssertEqual(code([0x3E]), "ERR_UNKNOWN_ADDRESS_CLASS")
        XCTAssertEqual(code([0x22]), "ERR_INVALID_HEADER_VERSION")
        XCTAssertEqual(code([0x02]), "ERR_INVALID_NORM_VERSION")
        XCTAssertEqual(code([0x04]), "ERR_INVALID_LENGTH")
        XCTAssertEqual(code([0x14, 0x01] + [UInt8](v1.suffix(48))), "ERR_INVALID_CURVE_BYTE")
        XCTAssertNil(code([0x04, 0xFF] + [UInt8](v1.suffix(48))))

        func hexCode(_ text: String) -> String? {
            do {
                _ = try AccountIdBytes.fromCanonicalHex(text)
                return nil
            } catch {
                return (error as? AccountIdCommitmentError)?.code
            }
        }
        XCTAssertEqual(hexCode("0401"), "ERR_INVALID_HEX_ADDRESS")
        XCTAssertEqual(hexCode("0x040"), "ERR_INVALID_HEX_ADDRESS")
        XCTAssertEqual(hexCode("0X04"), "ERR_INVALID_HEX_ADDRESS")
        XCTAssertEqual(hexCode("0x"), "ERR_INVALID_LENGTH")
        XCTAssertEqual(hexCode("0x0201"), "ERR_INVALID_NORM_VERSION")
        XCTAssertEqual(hexCode("0x0401"), "ERR_INVALID_LENGTH")
    }

    func testTextDecoderRefusesAnotherChainAndNonCanonicalSpellings() throws {
        let literals = try XCTUnwrap(positives[0]["i105"] as? [String: String])
        let sora = try XCTUnwrap(literals["sora"])
        let test = UInt16(try XCTUnwrap(discriminants["test"] as? Int))
        XCTAssertThrowsError(try AccountIdBytes.fromI105(sora, expectedDiscriminant: test)) {
            XCTAssertEqual(($0 as? AccountIdCommitmentError)?.code, "ERR_UNEXPECTED_NETWORK_PREFIX")
        }
        XCTAssertThrowsError(try AccountIdBytes.fromI105("x" + sora)) {
            XCTAssertEqual(($0 as? AccountIdCommitmentError)?.code, "ERR_MISSING_I105_SENTINEL")
        }
        XCTAssertThrowsError(try AccountIdBytes.fromI105("sora" + "0" + sora.dropFirst(4))) {
            XCTAssertEqual(($0 as? AccountIdCommitmentError)?.code, "ERR_INVALID_I105_CHAR")
        }
        let id = try AccountIdBytes.fromI105(sora)
        XCTAssertEqual(try AccountIdBytes.fromI105(id.toI105(chainDiscriminant: 42)).canonicalHex, id.canonicalHex)
        XCTAssertTrue(id.toI105(chainDiscriminant: 42).hasPrefix("n42"))
    }

    func testIdsOrderByTheirBytes() throws {
        let ids = try positives.map { try AccountIdBytes.parse(try hex($0["id_hex"])) }
        let sorted = ids.sorted()
        XCTAssertEqual(sorted.prefix { $0.accountClass == .singleKey }.count, 6)
        XCTAssertEqual(sorted.last?.accountClass, .protocolAccount)
    }

    // MARK: helpers

    private func assertWitnessDoesNotBind(_ admission: [String: Any]?, authority: AccountIdBytes) throws {
        guard let admission else { return }
        let witness = try XCTUnwrap(admission["witness"] as? [String: Any])
        let computed: AccountIdBytes
        switch witness["kind"] as? String {
        case "single":
            if let from = witness["key_from"] as? String {
                let vector = try XCTUnwrap(positives.first { $0["case_id"] as? String == from })
                let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
                computed = try AccountIdBytes.singleKey(
                    algorithm: try XCTUnwrap(controller["algorithm"] as? String),
                    publicKey: try hex(controller["public_key_hex"])
                )
            } else {
                computed = try AccountIdBytes.singleKey(
                    algorithm: try XCTUnwrap(witness["algorithm"] as? String),
                    publicKey: try hex(witness["public_key_hex"])
                )
            }
        case "multisig":
            let vector = try XCTUnwrap(positives.first { $0["case_id"] as? String == witness["members_from"] as? String })
            let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
            computed = try AccountIdBytes.multisig(
                version: 1,
                threshold: UInt16(try XCTUnwrap(controller["threshold"] as? Int)),
                members: try membersOf(controller)
            )
        default:
            return XCTFail("unknown witness kind")
        }
        XCTAssertNotEqual(computed, authority, admission["case_id"] as? String ?? "")
    }

    private func authorityBytes(_ vector: [String: Any]) throws -> Data {
        let authority = try XCTUnwrap(vector["authority"] as? String)
        if let positive = positives.first(where: { $0["case_id"] as? String == authority }) {
            return try hex(positive["id_hex"])
        }
        let negative = try XCTUnwrap(negatives.first { $0["case_id"] as? String == authority })
        return try hex(negative["input_hex"])
    }

    private func assertCode(_ vector: [String: Any], _ body: () throws -> Void) throws {
        let caseId = try XCTUnwrap(vector["case_id"] as? String)
        XCTAssertThrowsError(try body(), caseId) { error in
            XCTAssertEqual((error as? AccountIdCommitmentError)?.code, vector["expected_error"] as? String, caseId)
        }
    }

    private func preimageOf(_ vector: [String: Any]) throws -> Data {
        if let protocolInput = vector["protocol"] as? [String: Any] {
            return AccountIdCommitment.protocolPreimage(
                domain: try hex(protocolInput["domain_hex"]),
                fields: try XCTUnwrap(protocolInput["fields_hex"] as? [String]).map { try hex($0) }
            )
        }
        let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
        if controller["kind"] as? String == "single" {
            return try AccountIdCommitment.singleKeyPreimage(
                algorithm: try XCTUnwrap(controller["algorithm"] as? String),
                publicKey: try hex(controller["public_key_hex"])
            )
        }
        return try AccountIdCommitment.multisigPreimage(
            version: UInt8(try XCTUnwrap(controller["version"] as? Int)),
            threshold: UInt16(try XCTUnwrap(controller["threshold"] as? Int)),
            members: try membersOf(controller)
        )
    }

    private func idOf(_ vector: [String: Any]) throws -> AccountIdBytes {
        if let protocolInput = vector["protocol"] as? [String: Any] {
            return AccountIdBytes.protocolAccount(
                domain: try hex(protocolInput["domain_hex"]),
                fields: try XCTUnwrap(protocolInput["fields_hex"] as? [String]).map { try hex($0) }
            )
        }
        let controller = try XCTUnwrap(vector["controller"] as? [String: Any])
        if controller["kind"] as? String == "single" {
            return try AccountIdBytes.singleKey(
                algorithm: try XCTUnwrap(controller["algorithm"] as? String),
                publicKey: try hex(controller["public_key_hex"])
            )
        }
        return try AccountIdBytes.multisig(
            version: UInt8(try XCTUnwrap(controller["version"] as? Int)),
            threshold: UInt16(try XCTUnwrap(controller["threshold"] as? Int)),
            members: try membersOf(controller)
        )
    }

    private func membersOf(_ controller: [String: Any]) throws -> [AccountIdCommitmentMember] {
        try XCTUnwrap(controller["members"] as? [[String: Any]]).map { member in
            AccountIdCommitmentMember(
                algorithm: try XCTUnwrap(member["algorithm"] as? String),
                publicKey: try hex(member["public_key_hex"]),
                weight: UInt16(try XCTUnwrap(member["weight"] as? Int))
            )
        }
    }

    private func className(_ accountClass: AccountIdClass) -> String {
        switch accountClass {
        case .singleKey: return "single"
        case .multisig: return "multisig"
        case .protocolAccount: return "protocol"
        }
    }

    private func hex(_ value: Any?) throws -> Data {
        let text = Array(try XCTUnwrap(value as? String).utf8)
        guard text.count % 2 == 0 else { throw CocoaError(.coderInvalidValue) }
        return Data(try stride(from: 0, to: text.count, by: 2).map { offset in
            guard let byte = UInt8(String(decoding: text[offset..<offset + 2], as: UTF8.self), radix: 16) else {
                throw CocoaError(.coderInvalidValue)
            }
            return byte
        })
    }

    private static func loadFixture() throws -> [String: Any] {
        let path = "fixtures/account/id_commitment_vectors.json"
        var directory = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent()
        while !FileManager.default.fileExists(atPath: directory.appendingPathComponent(path).path) {
            let parent = directory.deletingLastPathComponent()
            guard parent.path != directory.path else { throw CocoaError(.fileNoSuchFile) }
            directory = parent
        }
        let data = try Data(contentsOf: directory.appendingPathComponent(path))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }
}
