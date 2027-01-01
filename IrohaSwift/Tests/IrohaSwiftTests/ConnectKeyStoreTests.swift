import CryptoKit
import XCTest
@testable import IrohaSwift

final class ConnectKeyStoreTests: XCTestCase {
    private func temporaryDirectory() throws -> URL {
        let url = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testGeneratePersistsKeypairAndAttestation() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))

        let (firstPair, firstAttestation) = try store.generateOrLoad(label: "wallet")
        XCTAssertEqual(firstAttestation.publicKeyDigest.count, 32)

        let (secondPair, secondAttestation) = try store.generateOrLoad(label: "wallet")
        XCTAssertEqual(firstPair.publicKey, secondPair.publicKey)
        XCTAssertEqual(firstPair.privateKey, secondPair.privateKey)
        XCTAssertEqual(firstAttestation, secondAttestation)

        // The entry holds the private key: other local users must not read it.
        for name in ["wallet.json", ".integrity.key"] {
            let attributes = try FileManager.default.attributesOfItem(
                atPath: dir.appendingPathComponent(name).path
            )
            XCTAssertEqual((attributes[.posixPermissions] as? NSNumber)?.intValue, 0o600, name)
        }
        XCTAssertEqual(try Set(FileManager.default.contentsOfDirectory(atPath: dir.path)),
                       ["wallet.json", ".integrity.key"])
    }

    private func mode(of url: URL) throws -> Int? {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        return (attributes[.posixPermissions] as? NSNumber)?.intValue
    }

    private func setMode(_ mode: Int, of url: URL) throws {
        try FileManager.default.setAttributes([.posixPermissions: NSNumber(value: mode)],
                                              ofItemAtPath: url.path)
    }

    func testReadTightensAnExistingKeyFile() throws {
        let url = try temporaryDirectory().appendingPathComponent("wallet.json")
        try Data("secret".utf8).write(to: url)
        for mode in [0o644, 0o640, 0o604, 0o600] {
            try setMode(mode, of: url)
            XCTAssertEqual(try readOwnerOnlyFile(at: url), Data("secret".utf8))
            XCTAssertEqual(try self.mode(of: url), 0o600, String(mode, radix: 8))
        }
    }

    func testReadReturnsNilOnlyForAMissingKeyFile() throws {
        let dir = try temporaryDirectory()
        XCTAssertNil(try readOwnerOnlyFile(at: dir.appendingPathComponent("absent.json")))

        let empty = dir.appendingPathComponent("empty.json")
        try Data().write(to: empty)
        XCTAssertEqual(try readOwnerOnlyFile(at: empty), Data())

        XCTAssertThrowsError(try readOwnerOnlyFile(at: dir)) { error in
            guard case ConnectKeyStoreError.corrupt = error else {
                return XCTFail("expected corrupt for a directory, got \(error)")
            }
        }
    }

    func testReadRefusesASymbolicLinkAndLeavesItsTargetAlone() throws {
        let dir = try temporaryDirectory()
        let target = dir.appendingPathComponent("target")
        try Data("secret".utf8).write(to: target)
        try setMode(0o644, of: target)
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))

        for destination in [target, dir.appendingPathComponent("absent")] {
            let link = dir.appendingPathComponent("wallet.json")
            try FileManager.default.createSymbolicLink(at: link, withDestinationURL: destination)
            let reads: [() throws -> Void] = [
                { _ = try readOwnerOnlyFile(at: link) },
                { _ = try store.generateOrLoad(label: "wallet") },
            ]
            for read in reads {
                XCTAssertThrowsError(try read()) { error in
                    guard case ConnectKeyStoreError.corrupt = error else {
                        return XCTFail("expected corrupt for a symbolic link, got \(error)")
                    }
                }
            }
            try store.delete(label: "wallet")
            XCTAssertThrowsError(try FileManager.default.destinationOfSymbolicLink(atPath: link.path))
        }
        XCTAssertEqual(try mode(of: target), 0o644)
        XCTAssertEqual(try Data(contentsOf: target), Data("secret".utf8))
    }

    func testLoadTightensAnExistingEntry() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))
        let (pair, _) = try store.generateOrLoad(label: "wallet")
        let entry = dir.appendingPathComponent("wallet.json")
        try setMode(0o644, of: entry)

        XCTAssertEqual(try store.generateOrLoad(label: "wallet").0, pair)
        XCTAssertEqual(try mode(of: entry), 0o600)
    }

    func testOnlyAKeyStoredWithUserPresenceMayPromptWhenRead() {
        let silent = ConnectKeyStore.keychainReadContext(for: .default)
        XCTAssertTrue(silent.interactionNotAllowed)

        // Such a key cannot be read at all while interaction is off.
        let prompting = ConnectKeyStore.keychainReadContext(
            for: .init(requireBiometrics: true, authenticationReason: "Sign in to Example")
        )
        XCTAssertFalse(prompting.interactionNotAllowed)
        XCTAssertEqual(prompting.localizedReason, "Sign in to Example")
        XCTAssertFalse(ConnectKeyStore.Configuration.default.authenticationReason.isEmpty)
    }

    func testRejectsInvalidLabel() throws {
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir)
        XCTAssertThrowsError(try store.generateOrLoad(label: "bad/label")) { error in
            guard case ConnectKeyStoreError.invalidLabel = error else {
                XCTFail("expected invalidLabel error, got \(error)")
                return
            }
        }
    }

    func testRejectsTraversalLabel() throws {
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))
        XCTAssertThrowsError(try store.delete(label: "../wallet")) { error in
            guard case ConnectKeyStoreError.invalidLabel = error else {
                XCTFail("expected invalidLabel error for traversal, got \(error)")
                return
            }
        }
    }

    func testRejectsPaddedLabel() throws {
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))

        XCTAssertThrowsError(try store.generateOrLoad(label: "  wallet ")) { error in
            guard case ConnectKeyStoreError.invalidLabel = error else {
                XCTFail("expected invalidLabel error, got \(error)")
                return
            }
        }
        XCTAssertThrowsError(try store.delete(label: "wallet\n")) { error in
            guard case ConnectKeyStoreError.invalidLabel = error else {
                XCTFail("expected invalidLabel error, got \(error)")
                return
            }
        }
    }

    func testDeleteRemovesEntry() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))

        _ = try store.generateOrLoad(label: "ephemeral")
        try store.delete(label: "ephemeral")

        let (pair, attestation) = try store.generateOrLoad(label: "ephemeral")
        XCTAssertEqual(attestation.publicKeyDigest.count, 32)
        XCTAssertEqual(pair.publicKey.count, 1184)
        XCTAssertEqual(pair.privateKey.count, 2400)
    }

    func testTamperDetectionRejectsModifiedRecord() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))
        let label = "secure-wallet"

        _ = try store.generateOrLoad(label: label)
        let path = dir.appendingPathComponent("\(label).json")
        var data = try Data(contentsOf: path)
        if !data.isEmpty {
            data[0] = data[0] ^ 0xFF
        }
        try data.write(to: path)

        XCTAssertThrowsError(try store.generateOrLoad(label: label)) { error in
            guard let storeError = error as? ConnectKeyStoreError else {
                XCTFail("expected ConnectKeyStoreError, got \(error)")
                return
            }
            switch storeError {
            case .corrupt, .integrityMismatch:
                return
            default:
                XCTFail("expected corruption error, got \(storeError)")
            }
        }
    }

    func testNonCanonicalHmacOrderingRejected() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
        let dir = try temporaryDirectory()
        let store = ConnectKeyStore(directory: dir, configuration: .init(preferKeychain: false))
        let label = "wallet"

        _ = try store.generateOrLoad(label: label)

        let path = dir.appendingPathComponent("\(label).json")
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let envelope = try decoder.decode(TestEnvelope.self, from: Data(contentsOf: path))

        let integrityKey = try Data(contentsOf: dir.appendingPathComponent(".integrity.key"))
        let nonCanonicalHmac = try makeNonCanonicalHmac(label: label, key: integrityKey, payload: envelope.payload)
        let rewritten = TestEnvelope(version: envelope.version, payload: envelope.payload, hmac: nonCanonicalHmac)

        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        try encoder.encode(rewritten).write(to: path)

        XCTAssertThrowsError(try store.generateOrLoad(label: label)) { error in
            guard case ConnectKeyStoreError.integrityMismatch = error else {
                XCTFail("expected integrityMismatch, got \(error)")
                return
            }
        }
    }

}

private struct TestEnvelope: Codable {
    let version: Int
    let payload: TestStoredKey
    let hmac: String
}

private struct TestStoredKey: Codable {
    let keyPair: ConnectKeyPair
    let attestation: ConnectKeyStore.Attestation
}

private func makeNonCanonicalHmac(label: String, key: Data, payload: TestStoredKey) throws -> String {
    let publicKey = try encodeJSONString(payload.keyPair.publicKey.base64EncodedString())
    let privateKey = try encodeJSONString(payload.keyPair.privateKey.base64EncodedString())
    let publicKeyDigest = try encodeJSONString(payload.attestation.publicKeyDigest.base64EncodedString())
    let deviceLabel = try encodeJSONString(payload.attestation.deviceLabel)
    let createdAt = try encodeDateJSONString(payload.attestation.createdAt)

    let keyPair = jsonObject(keys: ["publicKey", "privateKey"], values: [
        "publicKey": publicKey,
        "privateKey": privateKey,
    ])
    let attestation = jsonObject(keys: ["deviceLabel", "createdAt", "publicKeyDigest"], values: [
        "deviceLabel": deviceLabel,
        "createdAt": createdAt,
        "publicKeyDigest": publicKeyDigest,
    ])
    let payloadJSON = jsonObject(keys: ["keyPair", "attestation"], values: [
        "keyPair": keyPair,
        "attestation": attestation,
    ])

    let symmetricKey = SymmetricKey(data: key)
    var hmac = HMAC<SHA256>(key: symmetricKey)
    hmac.update(data: Data(label.utf8))
    hmac.update(data: Data(payloadJSON.utf8))
    return Data(hmac.finalize()).base64EncodedString()
}

private func jsonObject(keys: [String], values: [String: String]) -> String {
    let parts = keys.map { key in
        "\"\(key)\":\(values[key] ?? "null")"
    }
    return "{\(parts.joined(separator: ","))}"
}

private func encodeJSONString(_ value: String) throws -> String {
    let encoder = JSONEncoder()
    let data = try encoder.encode(value)
    guard let string = String(data: data, encoding: .utf8) else {
        throw CocoaError(.fileWriteUnknown)
    }
    return string
}

private func encodeDateJSONString(_ date: Date) throws -> String {
    let encoder = JSONEncoder()
    encoder.dateEncodingStrategy = .iso8601
    let data = try encoder.encode(date)
    guard let string = String(data: data, encoding: .utf8) else {
        throw CocoaError(.fileWriteUnknown)
    }
    return string
}
