import XCTest
@testable import IrohaSwift

/// `AccountAddress`, the SDK account: a wrapper over the 50 ID bytes
/// (`specs/account_id_commitment.md` sections 2.3, 2.4 and 3). Parsing, rendering and the
/// commitment are pure Swift and run without the native bridge; building an account from a key
/// admits the key through the native owner first.
final class AccountAddressTests: XCTestCase {
    func testGoldenRoundTrip() throws {
        let vector = try AccountIdVectors.load().positive("V1")
        let address = try AccountAddress.fromAdmittedKey(try XCTUnwrap(vector.publicKey), algorithm: "ed25519")

        XCTAssertEqual(try address.canonicalHex(), vector.canonicalHex)
        XCTAssertEqual(try address.canonicalBytes(), vector.id)
        XCTAssertEqual(try address.toI105(networkPrefix: 753), vector.i105Sora)
        XCTAssertEqual(try address.toI105(networkPrefix: 0x0171), vector.i105Test)
        XCTAssertEqual(address.accountClass, .singleKey)
        XCTAssertEqual(address.singleKeyAlgorithm, .ed25519)
        XCTAssertEqual(try AccountAddress.parseEncoded(vector.i105Sora, expectedPrefix: 753), address)
        XCTAssertEqual(try AccountAddress.fromI105(vector.i105Test), address)
    }

    func testFromAccountAdmitsTheKeyThroughTheNativeOwner() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "fromAccount admits the key through connect_norito_account_public_key_admit_v1"
        )
        let vector = try AccountIdVectors.load().positive("V1")
        XCTAssertEqual(
            try AccountAddress.fromAccount(publicKey: try XCTUnwrap(vector.publicKey), algorithm: "ed25519").canonicalBytes(),
            vector.id
        )
        XCTAssertThrowsError(try AccountAddress.fromAccount(publicKey: Data(repeating: 0x01, count: 31), algorithm: "ed25519")) {
            XCTAssertEqual($0 as? AccountAddressError, .invalidPublicKey)
        }
        XCTAssertThrowsError(try AccountAddress.fromAccount(publicKey: Data(repeating: 0, count: 1_952), algorithm: "ml-dsa")) {
            XCTAssertEqual($0 as? AccountAddressError, .invalidPublicKey)
        }
    }

    func testFromAccountWithoutTheBridgeBuildsNoAccount() throws {
        let vector = try AccountIdVectors.load().positive("V1")
        let publicKey = try XCTUnwrap(vector.publicKey)
        let bridge = NoritoNativeBridge.shared
        bridge.overrideBridgeAvailabilityForTests(false)
        defer { bridge.overrideBridgeAvailabilityForTests(nil) }
        XCTAssertFalse(bridge.isAccountAddressCodecAvailable)
        XCTAssertThrowsError(try AccountAddress.fromAccount(publicKey: publicKey, algorithm: "ed25519")) {
            XCTAssertEqual($0 as? AccountAddressError, .nativeBridgeUnavailable)
        }
    }

    func testEverySingleKeyVectorCommitsItsKeyPayload() throws {
        for vector in try AccountIdVectors.load().positives where vector.accountClass == "single" {
            let algorithm = try XCTUnwrap(vector.algorithm)
            let address = try AccountAddress.fromAdmittedKey(try XCTUnwrap(vector.publicKey), algorithm: algorithm)
            XCTAssertEqual(try address.canonicalBytes(), vector.id, vector.caseId)
            XCTAssertEqual(address.singleKeyAlgorithm?.wireName, algorithm, vector.caseId)
        }
    }

    func testSm2KeyPayloadIsTheDistidThenThePoint() throws {
        let vectors = try AccountIdVectors.load()
        for (caseId, distidLength) in [("V9", 188), ("V10", 189)] {
            let vector = vectors.positive(caseId)
            let payload = try XCTUnwrap(vector.publicKey)
            let point = Data(payload.suffix(Sm2Keypair.publicKeyLength))
            let distid = String(repeating: "a", count: distidLength)
            XCTAssertEqual(
                try AccountAddress.accountKeyPayload(publicKey: point, algorithm: "sm2", distid: distid),
                payload,
                caseId
            )
            XCTAssertEqual(try AccountAddress.fromAdmittedKey(payload, algorithm: "sm2").canonicalBytes(), vector.id, caseId)
        }
        XCTAssertThrowsError(try AccountAddress.accountKeyPayload(publicKey: Data(repeating: 4, count: 64), algorithm: "sm2", distid: nil)) {
            XCTAssertEqual($0 as? AccountAddressError, .invalidPublicKey)
        }
    }

    func testMultisigVectorsAreBuiltFromTheirPolicy() throws {
        for vector in try AccountIdVectors.load().positives where vector.accountClass == "multisig" {
            var builder = MultisigPolicyBuilder().setThreshold(try XCTUnwrap(vector.threshold))
            // The builder sorts the members, so they are added in reverse.
            for member in vector.members.reversed() {
                let algorithm = try XCTUnwrap(SigningAlgorithm.allCases.first { $0.wireName == member.algorithm })
                builder = builder.addMember(algorithm: algorithm, weight: member.weight, publicKey: member.publicKey)
            }
            var admitted: [String] = []
            let built = try builder.buildValidated { _, algorithm in admitted.append(algorithm) }
            XCTAssertEqual(try built.address.canonicalBytes(), vector.id, vector.caseId)
            XCTAssertEqual(admitted.count, vector.members.count, vector.caseId)
            XCTAssertEqual(built.policy.members.map(\.publicKey), vector.members.map(\.publicKey), vector.caseId)
            XCTAssertEqual(built.address.accountClass, .multisig, vector.caseId)
            XCTAssertNil(built.address.singleKeyAlgorithm, vector.caseId)
        }
    }

    func testProtocolVectorIsTheProtocolCommitment() throws {
        let vector = try AccountIdVectors.load().positive("V7")
        let id = AccountIdBytes.protocolAccount(domain: try XCTUnwrap(vector.protocolDomain), fields: vector.protocolFields)
        XCTAssertEqual(id.bytes, vector.id)
        XCTAssertEqual(try AccountAddress.fromCanonicalBytes(vector.id).accountClass, .protocolAccount)
    }

    func testNegativeVectorsFailWithTheirCodeOrParse() throws {
        for vector in try AccountIdVectors.load().negatives {
            switch vector.layer {
            case "id_bytes":
                let bytes = try XCTUnwrap(Data(hexString: try XCTUnwrap(vector.inputHex)), vector.caseId)
                if vector.outcome == "parses" {
                    XCTAssertNoThrow(try AccountAddress.fromCanonicalBytes(bytes), vector.caseId)
                    continue
                }
                XCTAssertThrowsError(try AccountAddress.fromCanonicalBytes(bytes), vector.caseId) {
                    XCTAssertEqual(($0 as? AccountAddressError)?.code, vector.expectedError, vector.caseId)
                }
            case "i105":
                let literal = try XCTUnwrap(vector.input, vector.caseId)
                XCTAssertThrowsError(try AccountAddress.fromI105(literal, expectedPrefix: vector.chainDiscriminant), vector.caseId) {
                    XCTAssertEqual(($0 as? AccountAddressError)?.code, vector.expectedError, vector.caseId)
                }
            case "hex":
                let literal = try XCTUnwrap(vector.input, vector.caseId)
                XCTAssertThrowsError(try AccountIdBytes.fromCanonicalHex(literal), vector.caseId) {
                    XCTAssertEqual(($0 as? AccountIdCommitmentError)?.code, vector.expectedError, vector.caseId)
                }
                XCTAssertThrowsError(try AccountAddress.parseEncoded(literal), vector.caseId) {
                    XCTAssertEqual($0 as? AccountAddressError, .unsupportedAddressFormat, vector.caseId)
                }
            default:
                continue
            }
        }
    }

    func testHeaderChecksFollowTheSection23Order() throws {
        let canonical = try AccountIdVectors.load().positive("V1").id
        for (header, expected) in [
            (UInt8(0x05), AccountAddressError.unexpectedExtensionFlag),
            (0x24, .invalidHeaderVersion(1)),
            (0x06, .invalidNormVersion(3)),
            (0x1C, .unknownAddressClass(3)),
        ] {
            var bytes = canonical
            bytes[bytes.startIndex] = header
            XCTAssertThrowsError(try AccountAddress.fromCanonicalBytes(bytes)) {
                XCTAssertEqual($0 as? AccountAddressError, expected, String(format: "0x%02x", header))
            }
        }
        var zeroCurve = canonical
        zeroCurve[zeroCurve.startIndex + 1] = 0
        XCTAssertThrowsError(try AccountAddress.fromCanonicalBytes(zeroCurve)) {
            XCTAssertEqual($0 as? AccountAddressError, .invalidCurveByte(0))
        }
    }

    func testParseEncodedRejectsCanonicalHex() throws {
        let vector = try AccountIdVectors.load().positive("V1")
        XCTAssertThrowsError(try AccountAddress.parseEncoded(vector.canonicalHex)) { error in
            XCTAssertEqual(error as? AccountAddressError, .unsupportedAddressFormat)
        }
    }

    func testCanonicalBytesRejectRetiredDomainSelectorPrefix() throws {
        let canonical = try AccountIdVectors.load().positive("V1").id
        var selectorPrefixed = Data([canonical[canonical.startIndex], 0x01])
        selectorPrefixed.append(contentsOf: (1...12).map(UInt8.init))
        selectorPrefixed.append(canonical.dropFirst())

        XCTAssertThrowsError(try AccountAddress.fromCanonicalBytes(selectorPrefixed)) {
            XCTAssertEqual($0 as? AccountAddressError, .invalidLength)
        }
    }

    func testParseEncodedRejectsFullwidthSentinelI105() throws {
        let canonical = try AccountIdVectors.load().positive("V1").i105Sora
        let noncanonical = canonical.replacingOccurrences(of: "sora", with: "ｓｏｒａ")

        XCTAssertThrowsError(try AccountAddress.fromI105(noncanonical, expectedPrefix: 753)) { error in
            XCTAssertEqual(error as? AccountAddressError, .missingI105Sentinel)
        }
        XCTAssertThrowsError(try AccountAddress.inspectI105NetworkPrefix(noncanonical, expectedPrefix: 753)) { error in
            XCTAssertEqual(error as? AccountAddressError, .missingI105Sentinel)
        }
        XCTAssertThrowsError(try AccountAddress.parseEncoded(noncanonical, expectedPrefix: 753)) { error in
            XCTAssertEqual(error as? AccountAddressError, .unsupportedAddressFormat)
        }
        for padded in [" " + canonical, canonical + "\n"] {
            XCTAssertThrowsError(try AccountAddress.fromI105(padded)) { error in
                XCTAssertEqual(error as? AccountAddressError, .unsupportedAddressFormat)
            }
        }
    }

    func testAccountAddressRejectsEmptyPublicKey() {
        XCTAssertThrowsError(
            try AccountAddress.fromAccount(publicKey: Data(), algorithm: "ed25519")
        ) { error in
            XCTAssertEqual(error as? AccountAddressError, .invalidPublicKey)
        }
    }

    func testI105PrefixMismatch() throws {
        let address = try AccountAddress.fromCanonicalBytes(try AccountIdVectors.load().positive("V1").id)
        let i105 = try address.toI105(networkPrefix: 5)
        XCTAssertThrowsError(try AccountAddress.parseEncoded(i105, expectedPrefix: 9)) { error in
            guard case let AccountAddressError.unexpectedNetworkPrefix(expected, found) = error else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(expected, 9)
            XCTAssertEqual(found, 5)
        }
    }

    func testInspectI105NetworkPrefixReportsProfileWithoutRewriting() throws {
        let address = try AccountAddress.fromCanonicalBytes(try AccountIdVectors.load().positive("V2").id)
        let minamoto = try address.toI105(networkPrefix: 0x02F1)
        let prefix = try AccountAddress.inspectI105NetworkPrefix(minamoto, expectedPrefix: 0x02F1)
        XCTAssertEqual(prefix.sentinel, "sora")
        XCTAssertEqual(prefix.chainDiscriminant, 0x02F1)
        XCTAssertEqual(prefix.profileName, "minamoto")

        let custom = try address.toI105(networkPrefix: 42)
        let customPrefix = try AccountAddress.inspectI105NetworkPrefix(custom)
        XCTAssertEqual(customPrefix.sentinel, "n42")
        XCTAssertEqual(customPrefix.chainDiscriminant, 42)
        XCTAssertNil(customPrefix.profileName)

        XCTAssertThrowsError(try AccountAddress.inspectI105NetworkPrefix(minamoto, expectedPrefix: 0x0171)) { error in
            guard case let AccountAddressError.unexpectedNetworkPrefix(expected, found) = error else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(expected, 0x0171)
            XCTAssertEqual(found, 0x02F1)
        }
    }

    func testI105RequiresSentinel() {
        XCTAssertThrowsError(try AccountAddress.fromI105("invalid"))
    }

    func testBridgePayloadRejectsFractionalField() {
        let payload = AccountAddressError.BridgePayload(code: "ERR_INVALID_I105_CHAR",
                                                        message: "ERR_INVALID_I105_CHAR",
                                                        fields: ["char": NSNumber(value: 1.5)])
        XCTAssertNil(AccountAddressError.fromBridgePayload(payload))
    }

    func testBridgePayloadRejectsOutOfRangeUInt16() {
        let payload = AccountAddressError.BridgePayload(code: "ERR_UNEXPECTED_NETWORK_PREFIX",
                                                        message: "ERR_UNEXPECTED_NETWORK_PREFIX",
                                                        fields: ["expected": 753, "found": 70000])
        XCTAssertNil(AccountAddressError.fromBridgePayload(payload))
    }

    func testBridgePayloadReadsTheSection23Codes() {
        XCTAssertEqual(
            AccountAddressError.fromBridgePayload(.init(code: "ERR_INVALID_CURVE_BYTE", message: "", fields: ["value": 0])),
            .invalidCurveByte(0)
        )
        XCTAssertEqual(
            AccountAddressError.fromBridgePayload(.init(code: "ERR_INVALID_HEX_ADDRESS", message: "", fields: [:])),
            .invalidHexAddress
        )
        for retired in ["ERR_UNKNOWN_CONTROLLER_TAG", "ERR_UNEXPECTED_TRAILING_BYTES", "ERR_KEY_PAYLOAD_TOO_LONG",
                        "ERR_INVALID_MULTISIG_POLICY", "ERR_INVALID_I105_PREFIX"] {
            XCTAssertNil(AccountAddressError.fromBridgePayload(.init(code: retired, message: "", fields: [:])), retired)
        }
    }

    func testI105TooShort() {
        XCTAssertThrowsError(try AccountAddress.fromI105("soraｱ")) { error in
            guard let addressError = error as? AccountAddressError else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(addressError.code, "ERR_I105_TOO_SHORT")
        }
    }

    func testRejectsNonCanonicalFullwidthKanaPayload() throws {
        let literal = try AccountIdVectors.load().positive("V1").i105Sora
        let halfwidth = try XCTUnwrap(literal.dropFirst(4).first { "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼﾋﾓｾｽ".contains($0) })
        let fullwidth = String(halfwidth).applyingTransform(.fullwidthToHalfwidth, reverse: true) ?? String(halfwidth)
        XCTAssertNotEqual(fullwidth, String(halfwidth))
        let nonCanonical = literal.replacingOccurrences(of: String(halfwidth), with: fullwidth)

        XCTAssertThrowsError(try AccountAddress.fromI105(nonCanonical, expectedPrefix: 753)) { error in
            guard let addressError = error as? AccountAddressError else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(addressError.code, "ERR_INVALID_I105_CHAR")
        }
    }

    func testCanonicalIdentityRecognitionDoesNotDependOnSwiftFeatureFlags() {
        for algorithm in ["ed25519", "secp256k1", "bls_normal", "bls_small", "ml-dsa", "ml-dsa-87",
            "gost3410-2012-256-paramset-a", "gost3410-2012-256-paramset-b",
            "gost3410-2012-256-paramset-c", "gost3410-2012-512-paramset-a",
            "gost3410-2012-512-paramset-b", "sm2", "aigis-sig2-sm3"] {
            XCTAssertThrowsError(try AccountAddress.fromAccount(publicKey: Data(), algorithm: algorithm)) {
                XCTAssertEqual($0 as? AccountAddressError, .invalidPublicKey, algorithm)
            }
        }
    }

    func testKnownMissingImplementationBridgeCategoryDoesNotDependOnMessageText() {
        for message in ["unavailable", "invalid key", "unknown curve"] {
            let payload = AccountAddressError.BridgePayload(code: "ERR_UNSUPPORTED_IMPLEMENTATION",
                message: message, fields: ["algorithm": "bls_normal", "operation": "public-key parsing"])
            let error = AccountAddressError.fromBridgePayload(payload)
            XCTAssertEqual(error, .unsupportedImplementation(algorithm: "bls_normal", operation: "public-key parsing"))
            XCTAssertEqual(error?.code, "ERR_UNSUPPORTED_IMPLEMENTATION")
        }
        XCTAssertEqual(AccountAddressError.unknownAlgorithm("future").code, "ERR_UNKNOWN_ALGORITHM")
        XCTAssertEqual(AccountAddressError.unknownCurve(255).code, "ERR_UNKNOWN_CURVE")
        XCTAssertNil(AccountAddressError.fromBridgePayload(.init(code: "ERR_UNSUPPORTED_ALGORITHM", message: "retired", fields: [:])))
    }

    func testNativeResourceCategoryDoesNotBecomeBridgeAbsence() {
        for diagnostic in ["arbitrary diagnostic", "implementation unavailable is only text"] {
            let payload = AccountAddressError.BridgePayload(code: "ERR_DECODE_RESOURCE_LIMIT",
                message: diagnostic, fields: [:])
            let error = AccountAddressError.fromBridgePayload(payload)
            XCTAssertEqual(error, .decodeResourceLimit)
            XCTAssertEqual(error?.code, "ERR_DECODE_RESOURCE_LIMIT")
            XCTAssertNotEqual(error, .nativeBridgeUnavailable)
        }
    }

    func testUnknownAlgorithmRejected() {
        XCTAssertThrowsError(
            try AccountAddress.fromAccount(publicKey: Data(repeating: 0xAA, count: 32),
                algorithm: "future-curve"
            )
        ) { error in
            guard case let AccountAddressError.unknownAlgorithm(name) = error else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(name.lowercased(), "future-curve")
        }
    }

    func testConfusableAlgorithmAliasesRejected() {
        let publicKey = Data(repeating: 0xAA, count: 32)
        let algorithms = [
            "",
            "   ",
            " ed25519",
            "ed25519 ",
            "\u{00A0}ML-DSA-65\u{00A0}",
            "\u{2003}ML-DSA-65\u{2003}",
            "future-curve", "ed", "ED25519", "secp", "SECP256K1",
            "mldsa", "ML-DSA-65", "ML_DSA_65", "ML_DSA-65",
            "bls-normal", "bls-small", "gost256a", "gost512b", "sm-2", "SM2",
            "ed\t25519",
            "ed 25519",
            "ed.25519",
            "ed/25519",
            "ed@25519",
            "ed#25519",
            "ed\u{200B}25519",
            "\u{0435}d25519",
            "secp256\u{212A}1",
            "ml\u{FF0D}dsa",
            "ML-DSA-44",
            "ML_DSA_87",
            "gost256\u{0430}",
        ]

        for algorithm in algorithms {
            XCTAssertThrowsError(
                try AccountAddress.fromAccount(publicKey: publicKey, algorithm: algorithm)
            ) { error in
                guard case let AccountAddressError.unknownAlgorithm(name) = error else {
                    return XCTFail("unexpected error for \(algorithm): \(error)")
                }
                XCTAssertEqual(name, algorithm)
            }
        }
    }

    func testMlDsaIdsNameTheirCurveOnly() throws {
        let vectors = try AccountIdVectors.load()
        for (caseId, algorithm, curve, size) in [("V3", "ml-dsa", UInt8(0x02), 1_952), ("V4", "ml-dsa-87", 0x10, 2_592)] {
            let vector = vectors.positive(caseId)
            XCTAssertEqual(vector.publicKey?.count, size, caseId)
            let address = try AccountAddress.fromCanonicalBytes(vector.id)
            XCTAssertEqual(try address.canonicalBytes().prefix(2), Data([0x04, curve]), caseId)
            XCTAssertEqual(address.singleKeyAlgorithm?.wireName, algorithm, caseId)
            XCTAssertEqual(try address.canonicalBytes().count, AccountIdCommitment.idLength, caseId)
        }
        // The default algorithm of `fromAccount` is ML-DSA-65.
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "fromAccount admits the key through the native owner"
        )
        let mlDsa = vectors.positive("V3")
        let key = try XCTUnwrap(mlDsa.publicKey)
        XCTAssertEqual(try AccountAddress.fromAccount(publicKey: key).canonicalBytes(), mlDsa.id)
        XCTAssertEqual(try AccountId.makeI105(publicKey: key), mlDsa.i105Sora)
    }

    func testDisplayFormats() throws {
        let vector = try AccountIdVectors.load().positive("V1")
        let address = try AccountAddress.fromCanonicalBytes(vector.id)
        let formats = try address.displayFormats()

        XCTAssertEqual(formats.networkPrefix, 753)
        XCTAssertEqual(formats.i105, vector.i105Sora)
        XCTAssertTrue(formats.i105Warning.contains("canonical I105 alphabet"))
        XCTAssertTrue(formats.i105Warning.contains("Base58 plus the 47 half-width katakana"))
    }

    func testBridgeCodecMatchesVectors() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "NoritoBridge not available"
        )
        let vectors = try AccountIdVectors.load()
        for vector in vectors.positives {
            for (prefix, literal) in [(UInt16(753), vector.i105Sora), (0x0171, vector.i105Test)] {
                let parsed = try XCTUnwrap(try NoritoNativeBridge.shared.parseAccountAddress(literal: literal, expectedPrefix: prefix))
                XCTAssertEqual(parsed.networkPrefix, prefix, vector.caseId)
                XCTAssertEqual(parsed.canonicalBytes, vector.id, vector.caseId)
                let render = try XCTUnwrap(
                    try NoritoNativeBridge.shared.renderAccountAddress(canonicalBytes: vector.id, networkPrefix: prefix),
                    vector.caseId
                )
                XCTAssertEqual(render.i105, literal, vector.caseId)
                XCTAssertEqual(render.canonicalHex.lowercased(), vector.canonicalHex, vector.caseId)
            }
        }
        for vector in vectors.negatives where vector.layer == "i105" {
            XCTAssertThrowsError(
                try NoritoNativeBridge.shared.parseAccountAddress(literal: try XCTUnwrap(vector.input), expectedPrefix: vector.chainDiscriminant),
                vector.caseId
            ) {
                XCTAssertEqual(($0 as? AccountAddressError)?.code, vector.expectedError, vector.caseId)
            }
        }
    }
}
