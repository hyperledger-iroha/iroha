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
                let decoded = try AccountIdBytes.fromI105(literal)
                XCTAssertEqual(decoded.discriminant, discriminant, "\(caseId) \(sentinel)")
                XCTAssertEqual(decoded.id, id, "\(caseId) \(sentinel)")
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
                } else {
                    XCTAssertEqual(vector["outcome"] as? String, "error", caseId)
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
                break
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

    /// Section 5.3 steps without a transaction, as the Rust vector test checks them: W1 (the
    /// authority's class), W2 (the witness class), W3 (the witness commitment) and W4 (the
    /// binding). W2b (N18, N19) is the node's multisig bundle check on a signed transaction; here
    /// only its precondition is checked, that the witness itself binds to the authority.
    func testAdmissionVectorsRefuseTheirWitnessBinding() throws {
        var steps: [String: String] = [:]
        for vector in negatives {
            let caseId = try XCTUnwrap(vector["case_id"] as? String)
            guard let admission = vector["layer"] as? String == "admission"
                ? vector : vector["admission"] as? [String: Any] else { continue }
            let authority = try AccountIdBytes.parse(try authorityBytes(admission))
            let witness = try XCTUnwrap(admission["witness"] as? [String: Any])
            let step = try XCTUnwrap(admission["expected_step"] as? String)
            steps[caseId] = step
            switch step {
            case "W1":
                XCTAssertEqual(authority.accountClass, .protocolAccount, caseId)
            case "W2":
                XCTAssertNotEqual(try witnessClass(witness), authority.accountClass, caseId)
            case "W3":
                XCTAssertThrowsError(try witnessId(witness), caseId) {
                    XCTAssertEqual($0 as? AccountIdCommitmentInputError, .nonCanonicalMemberOrder, caseId)
                }
                let forbidden = try XCTUnwrap(admission["forbidden_id_hex"] as? String)
                XCTAssertTrue(positives.allSatisfy { $0["id_hex"] as? String != forbidden }, caseId)
            case "W4":
                XCTAssertEqual(try witnessClass(witness), authority.accountClass, caseId)
                XCTAssertNotEqual(try witnessId(witness), authority, caseId)
            case "W2b":
                XCTAssertEqual(try witnessId(witness), authority, caseId)
            default:
                XCTFail("unknown step in \(caseId)")
            }
        }
        XCTAssertEqual(steps, [
            "N13": "W4", "N14": "W4", "N15": "W3", "N16": "W1", "N17": "W2",
            "N18": "W2b", "N19": "W2b", "N20": "W4",
        ])
    }

    func testSentinelsRoundTripAndAnotherChainIsRefusedAfterDecoding() throws {
        let id = try AccountIdBytes.parse(try hex(positive("V1")["id_hex"]))
        let protocolId = try AccountIdBytes.parse(try hex(positive("V7")["id_hex"]))
        let sora = id.toI105(chainDiscriminant: try discriminant("sora"))
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(sora, expectedDiscriminant: try self.discriminant("test")) },
                       "ERR_UNEXPECTED_NETWORK_PREFIX")
        XCTAssertTrue(id.toI105(chainDiscriminant: 0).hasPrefix("devQ"))
        let dev = try AccountIdBytes.fromI105(id.toI105(chainDiscriminant: 0))
        XCTAssertEqual(dev.discriminant, 0)
        XCTAssertEqual(dev.id, id)
        for discriminant: UInt16 in [42, 421, 7, 65_535] {
            for account in [id, protocolId] {
                let literal = account.toI105(chainDiscriminant: discriminant)
                XCTAssertTrue(literal.hasPrefix("n\(discriminant)"), literal)
                let decoded = try AccountIdBytes.fromI105(literal)
                XCTAssertEqual(decoded.discriminant, discriminant, literal)
                XCTAssertEqual(decoded.id, account, literal)
                XCTAssertEqual(try AccountIdBytes.fromI105(literal, expectedDiscriminant: discriminant), account, literal)
            }
            // A protocol ID's first base-105 digit is 1, spelled "2": its payload starts with a
            // digit, which a greedy reading of the sentinel would take as one more sentinel digit.
            let literal = Array(protocolId.toI105(chainDiscriminant: discriminant).unicodeScalars)
            XCTAssertEqual(literal["n\(discriminant)".unicodeScalars.count], "2")
        }
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(id.toI105(chainDiscriminant: 421), expectedDiscriminant: 42) },
                       "ERR_UNEXPECTED_NETWORK_PREFIX")
        let testLiteral = try XCTUnwrap((positive("V1")["i105"] as? [String: String])?["test"])
        let corrupted = String(testLiteral.dropLast()) + (testLiteral.hasSuffix("2") ? "3" : "2")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(corrupted, expectedDiscriminant: try self.discriminant("sora")) },
                       "ERR_CHECKSUM_MISMATCH")
    }

    func testTextErrorsFollowSection24() throws {
        let sora = try XCTUnwrap((positive("V1")["i105"] as? [String: String])?["sora"])
        func decode(_ literal: String) -> String? { code { _ = try AccountIdBytes.fromI105(literal) } }
        XCTAssertEqual(decode(String(sora.dropFirst(4))), "ERR_MISSING_I105_SENTINEL")
        XCTAssertEqual(decode("x" + sora), "ERR_MISSING_I105_SENTINEL")
        XCTAssertEqual(decode("sora"), "ERR_I105_TOO_SHORT")
        XCTAssertEqual(decode("soraQ"), "ERR_I105_TOO_SHORT")
        // A numeric spelling with a leading zero is no sentinel.
        XCTAssertEqual(decode("n0753" + sora.dropFirst(4)), "ERR_MISSING_I105_SENTINEL")
        XCTAssertThrowsError(try AccountIdBytes.fromI105(String(sora.dropLast()) + "0")) {
            XCTAssertEqual($0 as? AccountIdCommitmentError, .invalidI105Char("0"))
        }
        let bound = AccountIdCommitment.maxI105PayloadSymbols
        XCTAssertEqual(decode("sora" + String(repeating: "2", count: bound + 1)), "ERR_DECODE_RESOURCE_LIMIT")
        // The bound is checked before the alphabet.
        XCTAssertEqual(decode("sora" + String(repeating: "0", count: bound + 1)), "ERR_DECODE_RESOURCE_LIMIT")
        // Sentinels and symbols are Unicode scalars: a combining mark after "sora" is a payload
        // symbol outside the alphabet, not part of a character "a" with an accent.
        XCTAssertEqual(decode("sora\u{301}" + sora.dropFirst(4)), "ERR_INVALID_I105_CHAR")
    }

    func testResourceBoundIsInclusiveAndCountedInScalars() throws {
        let bound = AccountIdCommitment.maxI105PayloadSymbols
        XCTAssertEqual(bound, 16_384)
        func decode(_ literal: String) -> String? { code { _ = try AccountIdBytes.fromI105(literal) } }
        XCTAssertEqual(decode("sora" + String(repeating: "2", count: bound)), "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(decode("sora" + String(repeating: "2", count: bound + 1)), "ERR_DECODE_RESOURCE_LIMIT")
        // Scalars, not UTF-8 bytes: 6,000 kana are 18,000 bytes.
        XCTAssertEqual(decode("sora" + String(repeating: "ｲ", count: 6_000)), "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(decode("sora" + String(repeating: "ｲ", count: bound + 1)), "ERR_DECODE_RESOURCE_LIMIT")
        // Scalars, not characters: "2" and a combining mark are one character and two scalars.
        XCTAssertEqual(decode("sora" + String(repeating: "2\u{301}", count: bound / 2 + 1)), "ERR_DECODE_RESOURCE_LIMIT")
    }

    func testNumericSentinelsMeetTheResourceBoundBeforeAnyConversion() throws {
        // In "n42..." the reading n4 has the longest payload, one symbol more than n42.
        let bound = AccountIdCommitment.maxI105PayloadSymbols
        let over = "n42" + String(repeating: "2", count: bound)
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(over, expectedDiscriminant: 42) }, "ERR_DECODE_RESOURCE_LIMIT")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(over) }, "ERR_DECODE_RESOURCE_LIMIT")
        let atBound = "n42" + String(repeating: "2", count: bound - 1)
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(atBound) }, "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(atBound, expectedDiscriminant: 42) }, "ERR_CHECKSUM_MISMATCH")
    }

    func testOneLongReadingIsConvertedTheExpectedOneElseTheFirst() throws {
        // The payload after n42 is a valid checksum over 60 bytes with the retired header 0x02;
        // the readings n4, n429 and n4294 fail their checksum. Every reading is long, so which one
        // is converted decides the error.
        let literal = "n4294YGqhuﾀｿybｹｴjTﾍｹﾒﾂﾀbﾒｾﾛRVｹｷｺ1VﾂNｱC2AEｻpgPRﾀﾗfYvｵ7oﾍｶxｺｹﾆｷWｻDYGKhNBﾙﾉkpPQ9SQW"
        XCTAssertEqual(literal.unicodeScalars.count - 3, 77)
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(literal) }, "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(literal, expectedDiscriminant: 42) }, "ERR_INVALID_NORM_VERSION")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(literal, expectedDiscriminant: 4) }, "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(literal, expectedDiscriminant: 7) }, "ERR_CHECKSUM_MISMATCH")
    }

    func testNumericRetiredLiteralReportsItsNormalizationVersion() throws {
        // N7 under the sentinel n123: n1 and n12 fail their checksum, n123 decodes to the retired
        // header byte. The expected reading's text error comes first, then parser errors.
        let retired = try XCTUnwrap(negative("N7")["input"] as? String)
        XCTAssertTrue(retired.hasPrefix("sora"))
        let respelled = "n123" + retired.dropFirst(4)
        XCTAssertThrowsError(try AccountIdBytes.fromI105(respelled)) {
            XCTAssertEqual($0 as? AccountIdCommitmentError, .invalidNormVersion(1))
        }
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(respelled, expectedDiscriminant: 123) }, "ERR_INVALID_NORM_VERSION")
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105(respelled, expectedDiscriminant: 1) }, "ERR_CHECKSUM_MISMATCH")
        // n753 spells the named chain sora as a number, so it is no reading.
        XCTAssertEqual(code { _ = try AccountIdBytes.fromI105("n753" + retired.dropFirst(4)) }, "ERR_CHECKSUM_MISMATCH")
    }

    func testTwoIdsUnderTwoSentinelsAreAmbiguous() throws {
        let single = try AccountIdBytes.parse(try hex(positive("V1")["id_hex"]))
        let protocolId = try AccountIdBytes.parse(try hex(positive("V7")["id_hex"]))
        let both: [(discriminant: UInt16, reading: AccountIdBytes.NumericReading)?] = [
            (4, .id(protocolId)), (42, .id(single)), nil, nil, nil,
        ]
        for expected: UInt16? in [nil, 4, 42] {
            XCTAssertEqual(resolved(both, expected), "ERR_UNSUPPORTED_ADDRESS_FORMAT")
        }
        let one: [(discriminant: UInt16, reading: AccountIdBytes.NumericReading)?] = [
            (4, .undecodable(.checksumMismatch)), (42, .id(single)), nil, nil, nil,
        ]
        let found = try AccountIdBytes.resolveNumericReadings(one, expected: 4).get()
        XCTAssertEqual(found.discriminant, 42)
        XCTAssertEqual(found.id, single)
    }

    func testNumericErrorsPreferTheExpectedReadingThenParserErrors() {
        let readings: [(discriminant: UInt16, reading: AccountIdBytes.NumericReading)?] = [
            (4, .undecodable(.checksumMismatch)),
            (42, .refused(.invalidNormVersion(1))),
            (422, .unread),
            (4222, .undecodable(.invalidI105Char("0"))),
            nil,
        ]
        for expected: UInt16? in [nil, 42, 422] {
            XCTAssertEqual(resolved(readings, expected), "ERR_INVALID_NORM_VERSION")
        }
        XCTAssertEqual(resolved(readings, 4222), "ERR_INVALID_I105_CHAR")
        XCTAssertEqual(resolved([readings[0], readings[3], nil, nil, nil], nil), "ERR_CHECKSUM_MISMATCH")
        XCTAssertEqual(resolved([nil, nil, nil, nil, nil], nil), "ERR_MISSING_I105_SENTINEL")
    }

    func testNoLiteralReadsAsAnIdUnderTwoSentinels() {
        // The 66-symbol reading must be a protocol ID, whose first digit is 1; the 65-symbol
        // reading is its other 59 digits, whose header byte is 0x02 or 0x03, which no class has.
        for digest: UInt8 in [0x00, 0xFF] {
            let protocolBytes = [AccountIdClass.protocolAccount.header, 0x00] + [UInt8](repeating: digest, count: 48)
            let digits = AccountIdBytes.base105Digits(protocolBytes)
            XCTAssertEqual(digits.count, AccountIdBytes.longestIdPayloadSymbols - AccountIdBytes.checksumLength)
            XCTAssertEqual(digits.first, 1)
            let rest = AccountIdBytes.bytesOfBase105(Array(digits.dropFirst()))
            XCTAssertEqual(rest.count, AccountIdCommitment.idLength)
            XCTAssertTrue(rest.first == 0x02 || rest.first == 0x03)
            XCTAssertThrowsError(try AccountIdBytes.parse(Data(rest)))
        }
    }

    func testBase105RoundTripsLeadingZeroBytes() {
        let number = [UInt8](repeating: 0, count: 3) + [UInt8](repeating: 0xFF, count: 47)
        let digits = AccountIdBytes.base105Digits(number)
        XCTAssertEqual(Array(digits.prefix(3)), [0, 0, 0])
        XCTAssertEqual(AccountIdBytes.bytesOfBase105(digits), number)
        let zero = [UInt8](repeating: 0, count: 50)
        XCTAssertEqual(AccountIdBytes.base105Digits(zero), [Int](repeating: 0, count: 50))
        XCTAssertEqual(AccountIdBytes.bytesOfBase105([Int](repeating: 0, count: 50)), zero)
    }

    func testIdsOrderByTheirBytes() throws {
        let ids = try positives.map { try AccountIdBytes.parse(try hex($0["id_hex"])) }
        let sorted = ids.sorted()
        XCTAssertEqual(sorted.prefix { $0.accountClass == .singleKey }.count, 6)
        XCTAssertEqual(sorted.last?.accountClass, .protocolAccount)
    }

    // MARK: helpers

    /// The ID a witness commits to; throws the input error of a malformed witness.
    private func witnessId(_ witness: [String: Any]) throws -> AccountIdBytes {
        switch witness["kind"] as? String {
        case "single":
            if let from = witness["key_from"] as? String {
                let controller = try XCTUnwrap(positive(from)["controller"] as? [String: Any])
                return try AccountIdBytes.singleKey(
                    algorithm: try XCTUnwrap(controller["algorithm"] as? String),
                    publicKey: try hex(controller["public_key_hex"])
                )
            }
            return try AccountIdBytes.singleKey(
                algorithm: try XCTUnwrap(witness["algorithm"] as? String),
                publicKey: try hex(witness["public_key_hex"])
            )
        case "multisig":
            let controller = try XCTUnwrap(
                positive(try XCTUnwrap(witness["members_from"] as? String))["controller"] as? [String: Any]
            )
            var members = try membersOf(controller)
            if let order = witness["member_order"] as? [String] {
                members = try order.map { name in try XCTUnwrap(members.first { $0.algorithm == name }) }
            }
            return try AccountIdBytes.multisig(
                version: UInt8(try XCTUnwrap(controller["version"] as? Int)),
                threshold: UInt16(try XCTUnwrap(controller["threshold"] as? Int)),
                members: members
            )
        default:
            throw CocoaError(.coderInvalidValue)
        }
    }

    private func witnessClass(_ witness: [String: Any]) throws -> AccountIdClass {
        switch witness["kind"] as? String {
        case "single": return .singleKey
        case "multisig": return .multisig
        default: throw CocoaError(.coderInvalidValue)
        }
    }

    private func positive(_ caseId: String) throws -> [String: Any] {
        try XCTUnwrap(positives.first { $0["case_id"] as? String == caseId }, caseId)
    }

    private func negative(_ caseId: String) throws -> [String: Any] {
        try XCTUnwrap(negatives.first { $0["case_id"] as? String == caseId }, caseId)
    }

    private func discriminant(_ sentinel: String) throws -> UInt16 {
        UInt16(try XCTUnwrap(discriminants[sentinel] as? Int))
    }

    /// The `ERR_*` code `body` throws, or `nil` when it returns.
    private func code(_ body: () throws -> Void) -> String? {
        do {
            try body()
            return nil
        } catch {
            return (error as? AccountIdCommitmentError)?.code ?? "\(error)"
        }
    }

    private func resolved(
        _ readings: [(discriminant: UInt16, reading: AccountIdBytes.NumericReading)?],
        _ expected: UInt16?
    ) -> String? {
        code { _ = try AccountIdBytes.resolveNumericReadings(readings, expected: expected).get() }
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
