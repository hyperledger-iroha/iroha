import XCTest
@testable import IrohaSwift

final class ConnectEnvelopeCodecTests: XCTestCase {
    private func requireConnectBridge() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCodecAvailable &&
                NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect codec/crypto unavailable"
        )
    }

    func testEncryptSignResultOkRoundTrip() throws {
        try requireConnectBridge()

        let signature = try Self.validEd25519Signature(message: "connect envelope codec round trip")
        let key = Data(repeating: 0x4A, count: 32)
        let sessionID = Data(repeating: 0x5B, count: 32)

        let ciphertext = try ConnectEnvelopeCodec.encryptSignResultOk(sequence: 7,
                                                                      signature: signature,
                                                                      algorithm: "ed25519",
                                                                      key: key,
                                                                      sessionID: sessionID,
                                                                      direction: .walletToApp)
        let frame = try ConnectCodec.decode(ciphertext)
        let envelope = try ConnectEnvelope.decrypt(frame: frame, symmetricKey: key)
        XCTAssertEqual(envelope.sequence, 7)
        if case let .signResultOk(payload) = envelope.payload {
            XCTAssertEqual(payload.signature, signature)
            XCTAssertEqual(payload.algorithm.lowercased(), "ed25519")
        } else {
            XCTFail("Expected SignResultOk payload")
        }
    }

    func testMlDsaSignResultMatchesRustEnvelopeAndFrame() throws {
        try requireConnectBridge()
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { root.deleteLastPathComponent() }
        func fixture(_ file: String) throws -> [String: Any] {
            let bytes = try Data(contentsOf: root.appendingPathComponent("fixtures/connect/\(file)"))
            return try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        }
        func hex(_ fields: [String: Any], _ name: String) throws -> Data {
            let text = try XCTUnwrap(fields[name] as? String)
            return try XCTUnwrap(Data(hexString: text))
        }

        let result = try fixture("sign_result_ok_v1.json")
        let session = try fixture("session_vectors.json")
        let seq = try XCTUnwrap(result["seq"] as? UInt64)
        let algorithm = try XCTUnwrap(result["algorithm"] as? String)
        let signature = try hex(result, "signature_hex")
        let walletKey = try hex(session, "k_wallet_hex")
        let sid = try hex(session, "sid_hex")
        let envelope = try ConnectEnvelopeCodec.encodeSignResultOk(sequence: seq,
                                                                 algorithm: algorithm,
                                                                 signature: signature)
        XCTAssertEqual(envelope.base64EncodedString(), try XCTUnwrap(result["envelope_base64"] as? String))
        let frame = try ConnectEnvelopeCodec.encryptSignResultOk(sequence: seq,
                                                                signature: signature,
                                                                algorithm: algorithm,
                                                                key: walletKey,
                                                                sessionID: sid,
                                                                direction: .walletToApp)
        let encoded = try XCTUnwrap(result["frame_base64"] as? String)
        XCTAssertEqual(frame.base64EncodedString(), encoded)
        let original = try ConnectCodec.decode(XCTUnwrap(Data(base64Encoded: encoded)))
        XCTAssertEqual(original.sessionID, sid)
        XCTAssertEqual(original.direction, .walletToApp)
        let decrypted = try ConnectEnvelope.decrypt(frame: original, symmetricKey: walletKey)
        XCTAssertEqual(decrypted.sequence, seq)
        XCTAssertEqual(decrypted.payload, .signResultOk(signature: ConnectWalletSignature(
            algorithm: algorithm, signature: signature)))
    }

    func testEncryptControlRejectRoundTrip() throws {
        try requireConnectBridge()

        let key = Data(repeating: 0x2D, count: 32)
        let sessionID = Data(repeating: 0x3E, count: 32)

        let ciphertext = try ConnectEnvelopeCodec.encryptControlReject(sequence: 11,
                                                                       code: 403,
                                                                       codeID: "USER_DENIED",
                                                                       reason: "Rejected in test",
                                                                       key: key,
                                                                       sessionID: sessionID,
                                                                       direction: .walletToApp)
        let frame = try ConnectCodec.decode(ciphertext)
        let envelope = try ConnectEnvelope.decrypt(frame: frame, symmetricKey: key)
        XCTAssertEqual(envelope.sequence, 11)
        if case let .controlReject(reject) = envelope.payload {
            XCTAssertEqual(reject.code, 403)
            XCTAssertEqual(reject.codeID, "USER_DENIED")
            XCTAssertEqual(reject.reason, "Rejected in test")
        } else {
            XCTFail("Expected Control Reject payload")
        }
    }

    func testEncodeSignResultOkRejectsConfusableAlgorithmsBeforeBridge() {
        let signature = Data(repeating: 0x44, count: 64)
        for algorithm in [
            "",
            " ",
            "ED25519",
            " Ed25519 ",
            "ed25519 ",
            "Secp256k1",
            "ed\t25519",
            "ed\u{200B}25519",
            "\u{0435}d25519",
            "ed\u{FF0D}25519"
        ] {
            XCTAssertThrowsError(try ConnectEnvelopeCodec.encodeSignResultOk(sequence: 7,
                                                                             algorithm: algorithm,
                                                                             signature: signature)) { error in
                guard case ConnectEnvelopeCodecError.unsupportedSignatureAlgorithm = error else {
                    XCTFail("Expected unsupportedSignatureAlgorithm, got \(error)")
                    return
                }
            }
        }
    }

    func testEncodeSignResultOkRejectsMalformedEd25519Signature() throws {
        try requireConnectBridge()

        XCTAssertThrowsError(try ConnectEnvelopeCodec.encodeSignResultOk(sequence: 7,
                                                                         algorithm: "ed25519",
                                                                         signature: Data(repeating: 0, count: 64))) { error in
            XCTAssertEqual(error as? ConnectEnvelopeCodecError, .encodeFailed)
        }
    }

    func testEncryptEnvelopeValidatesLengths() {
        let envelope = Data([0x01, 0x02])
        XCTAssertThrowsError(try ConnectEnvelopeCodec.encryptEnvelope(envelope,
                                                                      key: Data(),
                                                                      sessionID: Data(repeating: 0x01, count: 32),
                                                                      direction: .walletToApp)) { error in
            XCTAssertEqual(error as? ConnectEnvelopeCodecError,
                           .invalidKeyLength(expected: 32, actual: 0))
        }
        XCTAssertThrowsError(try ConnectEnvelopeCodec.encryptEnvelope(envelope,
                                                                      key: Data(repeating: 0x01, count: 32),
                                                                      sessionID: Data(),
                                                                      direction: .walletToApp)) { error in
            XCTAssertEqual(error as? ConnectEnvelopeCodecError,
                           .invalidSessionIdentifierLength(expected: 32, actual: 0))
        }
    }

    private static func validEd25519Signature(message: String) throws -> Data {
        let signingKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x63, count: 32))
        return try signingKey.sign(Data(message.utf8))
    }
}
