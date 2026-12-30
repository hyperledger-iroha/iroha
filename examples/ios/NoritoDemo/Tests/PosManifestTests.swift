import XCTest
import CryptoKit
@testable import NoritoDemo

final class PosManifestTests: XCTestCase {
  private func manifestData() throws -> Data {
    let thisFile = URL(fileURLWithPath: #filePath)
    let repositoryRoot = thisFile
      .deletingLastPathComponent() // Tests
      .deletingLastPathComponent() // NoritoDemo
      .deletingLastPathComponent() // ios
      .deletingLastPathComponent() // examples
      .deletingLastPathComponent() // repository
    let manifestUrl = repositoryRoot
      .appendingPathComponent("fixtures/sdk/pos/manifest_v1.json")
    return try Data(contentsOf: manifestUrl)
  }

  func testManifestParsesAndVerifies() throws {
    let manifest = try PosManifestLoader.parse(data: try manifestData())
    XCTAssertEqual(manifest.manifestId, "pos-retail-v1")
    XCTAssertEqual(manifest.sequence, 7)
    XCTAssertEqual(
      manifest.operatorId,
      "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
    )
    XCTAssertEqual(manifest.backendRoots.count, 2)
  }

  func testSharedFixtureActivatesEveryRequiredTrustRoot() throws {
    // The required roles and the shared signed fixture must change together.
    let manifest = try PosManifestLoader.parse(data: try manifestData())
    let inWindow = Date(timeIntervalSince1970: TimeInterval(manifest.validFromMs) / 1000.0)
    let status = PosManifestStatus.from(manifest: manifest, now: inWindow)
    XCTAssertTrue(status.dualStatusHealthy, status.dualStatusLabel)
    XCTAssertTrue(status.backendRoots.allSatisfy(\.active))
  }

  func testTamperedSignatureFails() throws {
    let envelope = try fixtureEnvelope()
    var signature = envelope["operator_signature"]!
    signature.replaceSubrange(signature.startIndex...signature.startIndex,
                              with: signature.first == "0" ? "1" : "0")
    let tampered = envelopeData(payload: envelope["payload_base64"]!, signature: signature,
                                publicKey: envelope["operator_public_key"]!)
    XCTAssertThrowsError(try PosManifestLoader.parse(data: tampered)) { error in
      let description = (error as NSError).localizedDescription.lowercased()
      XCTAssertTrue(description.contains("signature"))
    }
  }

  func testDisplayedFieldSubstitutionRequiresANewSignature() throws {
    let envelope = try fixtureEnvelope()
    let payload = String(data: Data(base64Encoded: envelope["payload_base64"]!)!, encoding: .utf8)!
    let changed = payload.replacingOccurrences(of: "pos-retail-v1", with: "substituted-manifest")
    XCTAssertNotEqual(payload, changed)
    let bytes = envelopeData(payload: Data(changed.utf8).base64EncodedString(),
                             signature: envelope["operator_signature"]!,
                             publicKey: envelope["operator_public_key"]!)
    XCTAssertThrowsError(try PosManifestLoader.parse(data: bytes))
  }

  func testUnknownAndDuplicateSignedPayloadFieldsAreRejected() throws {
    let envelope = try fixtureEnvelope()
    let payload = String(data: Data(base64Encoded: envelope["payload_base64"]!)!, encoding: .utf8)!
    // Public RFC8032 testvector1. Each rejected payload has a genuine valid
    // signature, so failure exercises canonical field admission, not bad crypto.
    let seed = Data(hexString: "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")!
    let key = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
    let variants = [
      payload.replacingOccurrences(of: "\"sequence\":7", with: "\"sequence\":7,\"sequence\":7"),
      payload.replacingOccurrences(of: "\"label\":\"torii-admission\"",
                                   with: "\"label\":\"torii-admission\",\"label\":\"torii-admission\""),
      payload.replacingOccurrences(of: "\"sequence\":7", with: "\"foreign_field\":true,\"sequence\":7")
    ]
    for changed in variants {
      XCTAssertNotEqual(changed, payload)
      let bytes = Data(changed.utf8)
      let signature = try key.signature(for: bytes)
      XCTAssertTrue(key.publicKey.isValidSignature(signature, for: bytes))
      XCTAssertThrowsError(try PosManifestLoader.parse(data: envelopeData(
        payload: bytes.base64EncodedString(),
        signature: signature.map { String(format: "%02x", $0) }.joined(),
        publicKey: hex(key.publicKey.rawRepresentation)
      )))
    }
  }

  func testUnsignedOuterFieldsAndDuplicateEnvelopeKeysAreRejected() throws {
    let original = String(data: try manifestData(), encoding: .utf8)!
    for changed in [
      original.replacingOccurrences(of: "{", with: "{\"manifest_id\":\"substituted\",", range: original.startIndex..<original.index(after: original.startIndex)),
      original.replacingOccurrences(of: "{", with: "{\"payload_base64\":\"\",", range: original.startIndex..<original.index(after: original.startIndex))
    ] {
      XCTAssertNotEqual(original, changed)
      XCTAssertThrowsError(try PosManifestLoader.parse(data: Data(changed.utf8)))
    }
  }

  func testFixtureEnvelopeCarriesTheOperatorsOwnKey() throws {
    let envelope = try fixtureEnvelope()
    let operatorKey = try Curve25519.Signing.PrivateKey(rawRepresentation: Self.operatorSeed)
    XCTAssertEqual(envelope["operator_public_key"], hex(operatorKey.publicKey.rawRepresentation))
  }

  func testOperatorKeyThatDoesNotBindTheOperatorIsRefusedBeforeTheSignature() throws {
    let envelope = try fixtureEnvelope()
    let payload = Data(base64Encoded: envelope["payload_base64"]!)!
    // Forgery: the signed payload names the fixture operator; the envelope carries
    // the forger's own key and the forger's valid signature over the exact payload.
    let forger = try Curve25519.Signing.PrivateKey(rawRepresentation: Self.forgerSeed)
    let forgedSignature = try forger.signature(for: payload)
    XCTAssertTrue(forger.publicKey.isValidSignature(forgedSignature, for: payload))
    let forged = envelopeData(payload: envelope["payload_base64"]!,
                              signature: hex(forgedSignature),
                              publicKey: hex(forger.publicKey.rawRepresentation))
    assertRefused(forged, with: PosManifestLoader.operatorKeyMismatch)
    // A forged key whose signature does not verify still reports the binding:
    // it is checked before any signature.
    let zeroSignature = String(repeating: "0", count: 128)
    assertRefused(envelopeData(payload: envelope["payload_base64"]!, signature: zeroSignature,
                               publicKey: hex(forger.publicKey.rawRepresentation)),
                  with: PosManifestLoader.operatorKeyMismatch)
    // The operator's own key with that signature reaches the signature check.
    assertRefused(envelopeData(payload: envelope["payload_base64"]!, signature: zeroSignature,
                               publicKey: envelope["operator_public_key"]!),
                  with: "manifest signature verification failed")
  }

  func testOperatorKeyMustBePresentAndCanonical() throws {
    let envelope = try fixtureEnvelope()
    let key = envelope["operator_public_key"]!
    let missing = Data("{\"operator_signature\":\"\(envelope["operator_signature"]!)\",\"payload_base64\":\"\(envelope["payload_base64"]!)\"}\n".utf8)
    for changed in [
      missing,
      envelopeData(payload: envelope["payload_base64"]!, signature: envelope["operator_signature"]!,
                   publicKey: key.uppercased()),
      envelopeData(payload: envelope["payload_base64"]!, signature: envelope["operator_signature"]!,
                   publicKey: String(key.dropLast(2)))
    ] {
      XCTAssertThrowsError(try PosManifestLoader.parse(data: changed))
    }
  }

  // RFC8032 testvectors 1 and 2 are public synthetic material. Vector 1 is the
  // operator of the signed fixture; vector 2 is a forger.
  private static let operatorSeed = Data(hexString: "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")!
  private static let forgerSeed = Data(hexString: "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb")!

  private func hex<D: DataProtocol>(_ bytes: D) -> String {
    bytes.map { String(format: "%02x", $0) }.joined()
  }

  private func assertRefused(_ data: Data, with message: String,
                             file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertThrowsError(try PosManifestLoader.parse(data: data), file: file, line: line) { error in
      XCTAssertEqual((error as NSError).localizedDescription, message, file: file, line: line)
    }
  }

  private func fixtureEnvelope() throws -> [String: String] {
    try JSONDecoder().decode([String: String].self, from: manifestData())
  }

  private func envelopeData(payload: String, signature: String, publicKey: String) -> Data {
    Data("{\"operator_public_key\":\"\(publicKey)\",\"operator_signature\":\"\(signature)\",\"payload_base64\":\"\(payload)\"}\n".utf8)
  }
}
