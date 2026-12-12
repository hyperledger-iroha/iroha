import Foundation
import XCTest
@testable import IrohaSwift

/// The account controller after the flip: an ID holds no key or policy, a key is admitted by
/// the native owner without building an account, and a policy commits to its multisig ID
/// (`specs/account_id_commitment.md` sections 3 and 6.7).
final class AccountControllerFinalV1Tests: XCTestCase {
  func testCanonicalAccountParsersRejectSurroundingUnicodeWhitespace() throws {
    let literal = try AccountIdVectors.load().positive("V1").i105Sora
    let parsers: [(String) throws -> Void] = [
      { _ = try AccountAddress.parseEncoded($0) },
      { _ = try AccountAddress.fromI105($0) },
      { _ = try AccountAddress.fromI105($0, expectedPrefix: 753) },
      { _ = try AccountAddress.inspectI105NetworkPrefix($0) },
    ]
    for whitespace in [" ", "\t", "\r\n", "\u{00a0}", "\u{2003}", "\u{202f}", "\u{3000}"] {
      for invalid in [whitespace + literal, literal + whitespace] {
        for parse in parsers {
          XCTAssertThrowsError(try parse(invalid)) { error in
            XCTAssertEqual(error as? AccountAddressError, .unsupportedAddressFormat)
          }
        }
      }
    }
  }

  func testPublicAccountConstructionRequiresNativeAdmission() throws {
    let key = try keys(1)[0]
    if NoritoNativeBridge.shared.isAccountAddressCodecAvailable {
      XCTAssertNoThrow(try AccountAddress.fromAccount(publicKey: key, algorithm: "ed25519"))
    } else {
      XCTAssertThrowsError(try AccountAddress.fromAccount(publicKey: key, algorithm: "ed25519")) { error in
        XCTAssertEqual(error as? AccountAddressError, .nativeBridgeUnavailable)
      }
      XCTAssertThrowsError(try MultisigPolicyBuilder().setThreshold(1)
        .addMember(algorithm: .ed25519, weight: 1, publicKey: key).build()) { error in
        XCTAssertEqual(error as? AccountAddressError, .nativeBridgeUnavailable)
      }
    }
  }

  func testNativeAdmissionRejectsMalformedCurvePoints() throws {
    XCTAssertTrue(NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
                  "The final SDK requires the real ABI-34 key admission.")
    var cases: [(UInt8, Data)] = [
      (1, Data([1]) + Data(repeating: 0, count: 31)),
      (1, Data(repeating: 255, count: 32)),
      (4, Data([2]) + Data(repeating: 255, count: 32)),
      (3, Data(repeating: 255, count: 48)),
      (5, Data(repeating: 255, count: 96)),
      (15, Data([0, 0, 4]) + Data(repeating: 255, count: 64)),
    ]
    for curve: UInt8 in [10, 11, 12, 13, 14] {
      cases.append((curve, Data(repeating: 255, count: curve >= 13 ? 128 : 64)))
    }
    for (curve, key) in cases {
      XCTAssertThrowsError(try NoritoNativeBridge.shared.admitAccountPublicKey(curveId: curve, key: key)) { error in
        XCTAssertEqual(error as? AccountAddressError, .invalidPublicKey, "curve \(curve)")
      }
      // The commitment hashes whatever it is given: the parser never sees a key.
      let algorithm = try XCTUnwrap(AccountIdCommitment.algorithm(forCurveId: curve))
      let id = try AccountIdBytes.singleKey(algorithm: algorithm, publicKey: key)
      XCTAssertNoThrow(try AccountAddress.fromCanonicalBytes(id.bytes))
    }
  }

  func testAllRustOwnedFullControllerFixturesMatchCanonicalWire() throws {
    let url = URL(fileURLWithPath: #filePath)
      .deletingLastPathComponent().deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent()
      .appendingPathComponent("fixtures/account/multisig_wire_v1.json")
    let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    XCTAssertEqual(root["schema"] as? String, "iroha.account.multisig-wire.v1")
    XCTAssertEqual(root["chain_discriminant"] as? Int, 753)
    let positives = try XCTUnwrap(root["positive"] as? [[String: Any]])
    XCTAssertFalse(positives.isEmpty)
    for item in positives {
      let name = try XCTUnwrap(item["name"] as? String)
      let literal = try XCTUnwrap(item["i105"] as? String)
      let address = try AccountAddress.parseEncoded(literal, expectedPrefix: 753)
      let canonical = try XCTUnwrap(Data(hexString: XCTUnwrap(item["canonical_address_hex"] as? String)))
      XCTAssertEqual(try address.canonicalBytes(), canonical, name)
      let expected = try XCTUnwrap(Data(hexString: XCTUnwrap(item["account_id_payload_hex"] as? String)))
      XCTAssertEqual(try CanonicalNorito.encodeCompactAccountId(literal), expected, name)
      XCTAssertEqual(AccountIdCodec.encode(address), expected, name)
      XCTAssertTrue(AccountIdCodec.isCanonical(expected), name)
      let frame = try XCTUnwrap(noritoDecodeFrame(Data(hexString: XCTUnwrap(item["account_id_frame_hex"] as? String))!))
      XCTAssertEqual(Int(frame.header.flags), item["layout_flags"] as? Int, name)
      XCTAssertEqual(frame.payload, expected, name)
      if let policy = item["policy"] as? [String: Any] {
        let builder = MultisigPolicyBuilder()
          .setVersion(UInt8(try XCTUnwrap(policy["version"] as? Int)))
          .setThreshold(UInt16(try XCTUnwrap(policy["threshold"] as? Int)))
        for member in try XCTUnwrap(policy["members"] as? [[String: Any]]) {
          let algorithmName = try XCTUnwrap(member["algorithm"] as? String)
          builder.addMember(
            algorithm: try XCTUnwrap(SigningAlgorithm.allCases.first { $0.wireName == algorithmName }, name),
            weight: UInt16(try XCTUnwrap(member["weight"] as? Int)),
            publicKey: try XCTUnwrap(Data(hexString: try XCTUnwrap(member["public_key_hex"] as? String)))
          )
        }
        XCTAssertEqual(try builder.buildValidated { _, _ in }.address, address, name)
        XCTAssertEqual(address.accountClass, .multisig, name)
      } else {
        XCTAssertNotEqual(address.accountClass, .multisig, name)
      }
    }
    let negatives = try XCTUnwrap(root["negative"] as? [[String: Any]])
    for item in negatives {
      let name = try XCTUnwrap(item["name"] as? String)
      let payload = try XCTUnwrap(Data(hexString: XCTUnwrap(item["account_id_payload_hex"] as? String)))
      XCTAssertFalse(AccountIdCodec.isCanonical(payload), name)
    }
  }

  func testAccountEncodingAlwaysRequiresCanonicalAccountId() throws {
    let address = try AccountAddress.fromCanonicalBytes(try AccountIdVectors.load().positive("V1").id)
    let literal = try address.toI105(networkPrefix: AccountId.defaultNetworkPrefix)
    XCTAssertEqual(try CanonicalNorito.encodeAccountId(literal), address.noritoAccountIdPayload(layout: .fixed))
    XCTAssertEqual(try CanonicalNorito.encodeCompactAccountId(literal), address.noritoAccountIdPayload())
    for invalid in ["alice", "alice@wonderland.sora", "0x1234", try address.canonicalHex(), literal + " ", " " + literal] {
      XCTAssertThrowsError(try CanonicalNorito.encodeAccountId(invalid), invalid)
      XCTAssertThrowsError(try CanonicalNorito.encodeCompactAccountId(invalid), invalid)
    }
  }

  func testRetiredEmbeddedPolicyBytesAreRefused() throws {
    let publicKeys = try keys(2)
    let retired: [Data] = [
      try addressBytes(threshold: 2, members: [(publicKeys[0], 1), (publicKeys[1], 2)]),
      try addressBytes(threshold: 1, members: [(publicKeys[1], 1), (publicKeys[0], 1)]),
      try addressBytes(threshold: 1, members: [(publicKeys[0], 0)]),
      // A forged large count is refused at the header, before anything is read.
      Data([0x0a, 1, 1, 0, 1, 255, 255]),
    ]
    for bytes in retired {
      XCTAssertThrowsError(try AccountAddress.fromCanonicalBytes(bytes)) { error in
        XCTAssertEqual(error as? AccountAddressError, .invalidNormVersion(1))
      }
    }
  }

  func testFullU16CountRetainsAll256Members() throws {
    let publicKeys = try keys(256)
    let builder = MultisigPolicyBuilder().setThreshold(256)
    for key in publicKeys.reversed() { builder.addMember(algorithm: .ed25519, weight: 1, publicKey: key) }
    let built = try builder.buildValidated { _, _ in }
    XCTAssertEqual(built.policy.members.map(\.publicKey), publicKeys)
    XCTAssertEqual(built.policy.threshold, 256)
    let expected = try AccountIdBytes.multisig(
      version: 1,
      threshold: 256,
      members: publicKeys.map { AccountIdCommitmentMember(algorithm: "ed25519", publicKey: $0, weight: 1) }
    )
    XCTAssertEqual(built.address.idBytes, expected)
    let preimage = try AccountIdCommitment.multisigPreimage(
      version: 1,
      threshold: 256,
      members: publicKeys.map { AccountIdCommitmentMember(algorithm: "ed25519", publicKey: $0, weight: 1) }
    )
    XCTAssertEqual(Array(preimage[5..<7]), [1, 0])
  }

  func testBuilderRejectsInvalidPolicyAndCanonicalizesOnlyInputOrder() throws {
    let publicKeys = try keys(2)
    let build: (UInt8, UInt16, [(Data, UInt16)]) throws -> (policy: MultisigPolicy, address: AccountAddress) = { version, threshold, members in
      let builder = MultisigPolicyBuilder().setVersion(version).setThreshold(threshold)
      for (key, weight) in members { builder.addMember(algorithm: .ed25519, weight: weight, publicKey: key) }
      return try builder.buildValidated { _, _ in }
    }
    let invalidPolicies: [(UInt8, UInt16, [(Data, UInt16)])] = [
      (2, 1, [(publicKeys[0], 1)]), (1, 0, [(publicKeys[0], 1)]),
      (1, 2, [(publicKeys[0], 1)]), (1, 1, [(publicKeys[0], 0)]),
      (1, 1, [(publicKeys[0], 1), (publicKeys[0], 2)]),
    ]
    for (version, threshold, members) in invalidPolicies { XCTAssertThrowsError(try build(version, threshold, members)) }
    let first = try build(1, 2, [(publicKeys[0], 1), (publicKeys[1], 2)])
    let second = try build(1, 2, [(publicKeys[1], 2), (publicKeys[0], 1)])
    XCTAssertEqual(first.address, second.address)
    XCTAssertEqual(first.policy.ctap2Cbor, second.policy.ctap2Cbor)
    XCTAssertEqual(first.policy.digestBlake2b256, second.policy.digestBlake2b256)
    XCTAssertNotEqual(first.address, try build(1, 1, [(publicKeys[0], 1), (publicKeys[1], 2)]).address)
    XCTAssertNotEqual(first.address, try build(1, 2, [(publicKeys[0], 2), (publicKeys[1], 1)]).address)
  }

  func testMultisigIdsOfEveryMemberCountRoundTrip() throws {
    let publicKeys = try keys(256)
    var seen = Set<AccountAddress>()
    for count in [1, 2, 255, 256] {
      let builder = MultisigPolicyBuilder().setThreshold(UInt16(count))
      for key in publicKeys.prefix(count) { builder.addMember(algorithm: .ed25519, weight: 1, publicKey: key) }
      let address = try builder.buildValidated { _, _ in }.address
      XCTAssertEqual(try AccountAddress.fromCanonicalBytes(try address.canonicalBytes()), address, "member count \(count)")
      XCTAssertEqual(try AccountIdCodec.decode(AccountIdCodec.encode(address)), address, "member count \(count)")
      XCTAssertEqual(try address.canonicalBytes().count, AccountIdCommitment.idLength, "member count \(count)")
      XCTAssertTrue(seen.insert(address).inserted, "member count \(count)")
    }
  }

  private func keys(_ count: Int) throws -> [Data] {
    try (1...count).map { index in
      var seed = Data(repeating: 0, count: 32)
      seed[0] = UInt8(index & 255); seed[1] = UInt8(index >> 8)
      return try Keypair(privateKeyBytes: seed).publicKey
    }.sorted { $0.lexicographicallyPrecedes($1) }
  }

  /// The retired embedded multisig layout (header `0x0a`, norm version 1) with its policy.
  private func addressBytes(threshold: UInt16, members: [(Data, UInt16)]) throws -> Data {
    var bytes = Data([0x0a, 1, 1])
    func append(_ value: UInt16) { bytes.append(UInt8(value >> 8)); bytes.append(UInt8(value & 255)) }
    append(threshold); append(UInt16(members.count))
    for (key, weight) in members {
      bytes.append(1); append(weight); append(UInt16(key.count)); bytes.append(key)
    }
    return bytes
  }
}
