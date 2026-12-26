import Foundation
import XCTest
@testable import IrohaSwift

/// Typed-call instructions and vouchers over the fixture that every SDK shares. A missing native
/// export fails.
final class KaigiSessionCallsV1Tests: XCTestCase {
  func testBuildersEncodeTheFixtureInstructions() throws {
    let fixture = try Fixture.load()
    let call = try fixture.call()
    let tariff = try fixture.tariff()
    let key = try fixture.voucherKey()
    defer { key.close() }
    let built: [(String, KaigiSessionInstructionV1)] = [
      ("setMediaKey", KaigiSessionCallsV1.setMediaKey(
        callID: call.callID, mediaKey: try .of(publicKey: fixture.media_public_key))),
      ("withdrawMediaKey", KaigiSessionCallsV1.withdrawMediaKey(callID: call.callID)),
      ("setTariff", KaigiSessionCallsV1.setTariff(callID: call.callID, tariff: tariff)),
      ("fundUsage", try KaigiSessionCallsV1.fundUsage(
        call, tariff: tariff, voucherKey: key, amount: fixture.deposit)),
      ("topUpUsage", try KaigiSessionCallsV1.topUpUsage(
        call, tariff: tariff, voucherKey: key, amount: fixture.top_up)),
      ("claimUsage", try KaigiSessionCallsV1.claimUsage(
        call, voucher: KaigiUsageVoucherV1(frame: fixture.voucher),
        voucherPublicKey: hex(fixture.voucher_public_key))),
      ("refundUsage", try KaigiSessionCallsV1.refundUsage(callID: call.callID, payer: fixture.payer_id)),
      ("prune", KaigiSessionCallsV1.prune(callID: call.callID)),
    ]
    XCTAssertEqual(built.map(\.0), fixture.instructions.map(\.name))
    for (item, (name, instruction)) in zip(fixture.instructions, built) {
      XCTAssertEqual(instruction.wireID, item.wire_id, name)
      XCTAssertEqual(try instruction.standaloneInstructionBoxFrame(), item.instruction, name)
    }
  }

  func testMediaKeyIDsComeFromTheCompletePublicKey() throws {
    let fixture = try Fixture.load()
    let id = try KaigiMediaKeyIdV1.of(publicKey: fixture.media_public_key)
    XCTAssertEqual(id.bytes, try hex(fixture.media_key_id))
    XCTAssertEqual(try KaigiMediaKeyIdV1(bytes: id.bytes), id)
    for invalid in ["", "not a key", fixture.media_public_key.lowercased()] {
      assertRefused(.invalidInput) { try KaigiMediaKeyIdV1.of(publicKey: invalid) }
    }
    XCTAssertThrowsError(try KaigiMediaKeyIdV1(bytes: Data(count: 32)))
  }

  func testVouchersMatchTheSharedDigestSignatureAndFrame() throws {
    let fixture = try Fixture.load()
    let body = try fixture.body()
    XCTAssertEqual(body.frame, fixture.voucher_body)
    XCTAssertEqual(try body.signingDigest(), try hex(fixture.voucher_digest))
    let key = try fixture.voucherKey()
    defer { key.close() }
    let voucher = try key.sign(body)
    XCTAssertEqual(voucher.body, body)
    XCTAssertEqual(voucher.signature, try hex(fixture.voucher_signature))
    XCTAssertEqual(voucher.frame, fixture.voucher)
    XCTAssertEqual(try KaigiUsageVoucherV1(frame: voucher.frame), voucher)
    try voucher.verify(voucherPublicKey: hex(fixture.voucher_public_key))
  }

  func testEveryFixtureVoucherNegativeIsRefusedWithItsCode() throws {
    let fixture = try Fixture.load()
    let deposited = try hex(fixture.voucher_public_key)
    XCTAssertGreaterThanOrEqual(fixture.voucher_negatives.count, 11)
    for negative in fixture.voucher_negatives {
      let code = try XCTUnwrap(KaigiProofErrorCodeV1(rawValue: negative.code))
      let key = try negative.voucher_key.map(hex) ?? deposited
      assertRefused(code, negative.name) {
        try KaigiUsageVoucherV1(frame: negative.voucher ?? fixture.voucher).verify(voucherPublicKey: key)
      }
    }
    let call = try fixture.call()
    XCTAssertFalse(fixture.claim_negatives.isEmpty)
    for negative in fixture.claim_negatives {
      let voucher = try KaigiUsageVoucherV1(frame: XCTUnwrap(negative.voucher))
      try voucher.verify(voucherPublicKey: deposited)
      assertRefused(.invalidStatement, negative.name) {
        try KaigiSessionCallsV1.claimUsage(call, voucher: voucher, voucherPublicKey: deposited)
      }
    }
    for count in [0, 39, 40, fixture.voucher.count - 1] {
      assertRefused(.invalidStatement) { try KaigiUsageVoucherV1(frame: fixture.voucher.prefix(count)) }
    }
  }

  func testClaimsNeedTheKeyOfTheDeposit() throws {
    let fixture = try Fixture.load()
    let other = try KaigiVoucherKeyV1.generate()
    defer { other.close() }
    let voucher = try KaigiUsageVoucherV1(frame: fixture.voucher)
    let call = try fixture.call()
    assertRefused(.proofRejected) {
      try KaigiSessionCallsV1.claimUsage(call, voucher: voucher, voucherPublicKey: other.publicKey)
    }
  }

  func testValuesThatTheLedgerAlwaysRefusesAreRefusedLocally() throws {
    let fixture = try Fixture.load()
    for window in fixture.refused_claim_windows_ms {
      assertRefused(.invalidStatement) { try fixture.tariff(window: window) }
    }
    for price in fixture.refused_prices {
      assertRefused(.invalidStatement) { try fixture.tariff(price: price) }
    }
    _ = try fixture.tariff(window: KaigiTariffV1.claimWindowsMs.lowerBound)
    _ = try fixture.tariff(window: KaigiTariffV1.claimWindowsMs.upperBound)
    let call = try fixture.call()
    let tariff = try fixture.tariff()
    let key = try fixture.voucherKey()
    defer { key.close() }
    for amount in fixture.refused_deposits {
      assertRefused(.invalidStatement) {
        try KaigiSessionCallsV1.fundUsage(call, tariff: tariff, voucherKey: key, amount: amount)
      }
    }
    for amount in fixture.refused_top_ups {
      assertRefused(.invalidStatement) {
        try KaigiSessionCallsV1.topUpUsage(call, tariff: tariff, voucherKey: key, amount: amount)
      }
    }
    assertRefused(.invalidStatement) {
      try KaigiUsageVoucherBodyV1(call: call, payer: fixture.payer_id, serial: 0, cumulativeMs: 0)
    }
    XCTAssertThrowsError(try fixture.tariff(price: "0.250"))
  }

  func testDepositsAreComparedWithThePriceAsDecimals() throws {
    let fixture = try Fixture.load()
    for (price, covered, short) in [("0.25", "0.25", "0.249"), ("9.5", "10", "9.49"), ("3", "3.1", "2.9")] {
      let tariff = try fixture.tariff(price: price)
      XCTAssertTrue(tariff.coversOneMinute(covered), price)
      XCTAssertFalse(tariff.coversOneMinute(short), price)
    }
  }

  func testVoucherKeysAreOwnedRedactedAndCleared() throws {
    let fixture = try Fixture.load()
    let key = try fixture.voucherKey()
    XCTAssertEqual(key.publicKey, try hex(fixture.voucher_public_key))
    XCTAssertEqual("\(key)", "KaigiVoucherKeyV1([REDACTED])")
    XCTAssertEqual(try key.exportCopy(), try hex(fixture.voucher_seed))
    XCTAssertFalse(key.storage.clearedForTest)
    key.close()
    XCTAssertTrue(key.storage.clearedForTest)
    assertRefused(.invalidInput) { try key.sign(fixture.body()) }
    XCTAssertNotEqual(try KaigiVoucherKeyV1.generate().publicKey, try KaigiVoucherKeyV1.generate().publicKey)
    assertRefused(.invalidInput) { try KaigiVoucherKeyV1(bytes: Data(count: 31)) }
  }

  func testToriiAnswersCarryWhatAMemberNeedsToPay() throws {
    let fixture = try Fixture.load()
    let reads = try Reads.load(fixture)
    let view = try reads.callView()
    XCTAssertEqual(view.status, .active)
    XCTAssertEqual(view.tariff, try fixture.tariff())
    XCTAssertEqual(try view.callInstance(), try fixture.call())
    let paying = try reads.participation()
    XCTAssertEqual(try paying.callInstance(), try fixture.call())
    let deposit = try XCTUnwrap(paying.deposit)
    let answered = try XCTUnwrap(reads.answers["participation"]?["deposit"] as? [String: Any])
    XCTAssertEqual(
      deposit,
      try KaigiDepositV1(
        serial: fixture.voucher_serial, voucherPublicKey: hex(fixture.voucher_public_key),
        funded: fixture.deposit, paid: XCTUnwrap(answered["paid"] as? String),
        claimedMs: XCTUnwrap(answered["claimed_ms"] as? UInt64), meteredMs: 0,
        presentSinceMs: XCTUnwrap(answered["present_since_ms"] as? UInt64), departedAtMs: nil))

    var left = answered
    left["present_since_ms"] = NSNull()
    left["departed_at_ms"] = 1_700_000_002_000
    let departed = try XCTUnwrap(reads.participation(["deposit": left]).deposit)
    XCTAssertNil(departed.presentSinceMs)
    XCTAssertEqual(departed.departedAtMs, 1_700_000_002_000)
  }

  func testACallWithoutAnInstanceIsNotATypedCall() throws {
    let reads = try Reads.load(Fixture.load())
    let view = try reads.callView(["instance_hex": nil, "tariff": nil])
    let member = try reads.participation(["instance_hex": nil, "deposit": nil])
    XCTAssertNil(view.tariff)
    XCTAssertNil(member.deposit)
    for read in [view.callInstance, member.callInstance] {
      XCTAssertThrowsError(try read()) {
        XCTAssertEqual(
          $0 as? KaigiProofErrorV1, .invalidStatement("the call is not a typed call"))
      }
    }
  }

  func testEveryAlteredToriiAnswerIsRefused() throws {
    let reads = try Reads.load(Fixture.load())
    XCTAssertEqual(reads.negatives.count, 20)
    for negative in reads.negatives {
      let field = try XCTUnwrap(negative["field"] as? String)
      let name = try XCTUnwrap(negative["name"] as? String)
      let change = [field: negative["value"]]
      if negative["read"] as? String == "call" {
        assertRefused(.invalidStatement, name) { try reads.callView(change) }
      } else {
        assertRefused(.invalidStatement, name) { try reads.participation(change) }
      }
    }
  }

  private func assertRefused<T>(
    _ code: KaigiProofErrorCodeV1, _ label: String = "", line: UInt = #line, _ action: () throws -> T
  ) {
    XCTAssertThrowsError(try action(), label, line: line) {
      let refused = $0 as? KaigiProofErrorV1
      XCTAssertEqual(refused?.code, code, "\(label): \($0)", line: line)
      XCTAssertFalse(refused?.message.isEmpty ?? true, label, line: line)
    }
  }
}

private func hex(_ value: String) throws -> Data { try XCTUnwrap(Data(hexString: value)) }

/// Torii's answers about the fixture's call, and the changes that every SDK refuses.
private struct Reads {
  let answers: [String: [String: Any]]
  let negatives: [[String: Any]]
  let call: KaigiCallInstanceV1
  let member: String

  static func load(_ fixture: Fixture) throws -> Reads {
    let json = try JSONSerialization.jsonObject(with: Fixture.bytes()) as? [String: Any]
    let reads = try XCTUnwrap(json?["reads"] as? [String: Any])
    return try Reads(
      answers: reads.compactMapValues { $0 as? [String: Any] },
      negatives: XCTUnwrap(reads["negatives"] as? [[String: Any]]),
      call: fixture.call(), member: fixture.payer_id)
  }

  func callView(_ changes: [String: Any?] = [:]) throws -> KaigiCallViewV1 {
    try KaigiCallViewV1(
      networkID: call.networkID, callID: call.callID, response: answer("call", changes))
  }

  func participation(_ changes: [String: Any?] = [:]) throws -> KaigiParticipationV1 {
    try KaigiParticipationV1(
      networkID: call.networkID, callID: call.callID, originalAccountID: member,
      response: answer("participation", changes))
  }

  /// The shared answer with some fields changed; a nil field is absent.
  private func answer(_ read: String, _ changes: [String: Any?]) throws -> Data {
    var fields = try XCTUnwrap(answers[read])
    for (name, value) in changes { fields[name] = value }
    return try JSONSerialization.data(withJSONObject: fields)
  }
}

/// The typed-call fixture written by `crates/iroha_core_zk/examples/kaigi_session_fixtures.rs`.
private struct Fixture: Decodable {
  struct Instruction: Decodable {
    let name: String
    let wire_id: String
    let instruction: Data
  }
  struct Negative: Decodable {
    let name: String
    let code: Int32
    let voucher: Data?
    let voucher_key: String?
  }

  let network_id: String
  let domain_id: String
  let call_name: String
  let instance: String
  let payer_id: String
  let asset_definition_id: String
  let price_per_minute: String
  let claim_window_ms: UInt64
  let deposit: String
  let top_up: String
  let media_public_key: String
  let media_key_id: String
  let voucher_seed: String
  let voucher_public_key: String
  let voucher_serial: UInt64
  let voucher_cumulative_ms: UInt64
  let voucher_body: Data
  let voucher_digest: String
  let voucher_signature: String
  let voucher: Data
  let instructions: [Instruction]
  let voucher_negatives: [Negative]
  let claim_negatives: [Negative]
  let refused_claim_windows_ms: [UInt64]
  let refused_prices: [String]
  let refused_deposits: [String]
  let refused_top_ups: [String]

  static func bytes() throws -> Data {
    let root = URL(fileURLWithPath: #filePath)
      .deletingLastPathComponent().deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent()
    return try Data(
      contentsOf: root.appendingPathComponent("fixtures/kaigi/session_instructions_v1.json"))
  }

  static func load() throws -> Fixture { try JSONDecoder().decode(Fixture.self, from: bytes()) }

  func call() throws -> KaigiCallInstanceV1 {
    try KaigiCallInstanceV1(
      networkID: NetworkId(bytes: hex(network_id)),
      callID: KaigiIdV1(domainID: domain_id, callName: call_name),
      instance: KaigiHashV1(bytes: hex(instance)))
  }
  func tariff(price: String? = nil, window: UInt64? = nil) throws -> KaigiTariffV1 {
    try KaigiTariffV1(
      assetDefinitionID: asset_definition_id, pricePerMinute: price ?? price_per_minute,
      claimWindowMs: window ?? claim_window_ms)
  }
  func voucherKey() throws -> KaigiVoucherKeyV1 { try KaigiVoucherKeyV1(bytes: hex(voucher_seed)) }
  func body() throws -> KaigiUsageVoucherBodyV1 {
    try KaigiUsageVoucherBodyV1(
      call: call(), payer: payer_id, serial: voucher_serial, cumulativeMs: voucher_cumulative_ms)
  }
}
