import Foundation
import XCTest
@testable import IrohaSwift

/// Private Kaigi proving over the fixture that every SDK shares. A missing native export fails.
final class KaigiPrivateCallsV1Tests: XCTestCase {
  func testStatementsOutputsAndProofsMatchTheSharedFixture() throws {
    let fixture = try Fixture.load()
    for item in fixture.cases {
      let statement = try fixture.statement(item.name)
      XCTAssertEqual(statement.frame, item.statement, item.name)
      let blinding = try fixture.blinding(item.name)
      XCTAssertEqual(try KaigiProofsV1.derive(statement, blinding: blinding), try item.outputs(), item.name)
      try KaigiProofsV1.verify(
        statement, artifacts: item.artifacts(), verifyingKeyHash: fixture.keyHash(item.name))
    }
    let hashes = try KaigiProofsV1.verifyingKeyHashes()
    XCTAssertEqual(hashes.authorization, try fixture.keyHash("join"))
    XCTAssertEqual(hashes.usage, try fixture.keyHash("usage"))
  }

  func testBuildersReturnTheFixtureInstructionAroundAFreshProof() throws {
    let fixture = try Fixture.load()
    let output = ProcessInfo.processInfo.environment["IROHA_KAIGI_PROOF_OUTPUT_DIR"]
    for item in fixture.cases {
      let built = try fixture.build(item.name, blinding: fixture.blinding(item.name))
      // The proof is randomized; every other byte is fixed.
      let (proof, pinned) = try replacingProof(built, with: item.proof)
      XCTAssertEqual(try pinned.standaloneInstructionBoxFrame(), item.instruction, item.name)
      XCTAssertNotEqual(proof, item.proof, item.name)
      try KaigiProofsV1.verify(
        fixture.statement(item.name),
        artifacts: KaigiProofArtifactsV1(outputs: item.outputs(), proof: proof),
        verifyingKeyHash: fixture.keyHash(item.name))
      if let output {
        try built.standaloneInstructionBoxFrame()
          .write(to: URL(fileURLWithPath: output).appendingPathComponent("swift-\(item.name).norito"))
      }
    }
  }

  func testEveryFixtureNegativeIsRefusedWithItsCode() throws {
    let fixture = try Fixture.load()
    let native = try KaigiProofNativeV1.shared()
    XCTAssertGreaterThanOrEqual(fixture.negatives.count, 40)
    for negative in fixture.negatives {
      let item = try fixture.item(negative.case)
      let label = "\(negative.case)/\(negative.name)"
      XCTAssertThrowsError(
        try native.verify(
          statement: negative.statement ?? item.statement,
          artifacts: (negative.outputs ?? item.outputs().bytes) + (negative.proof ?? item.proof),
          verifyingKeyHash: negative.key_hash ?? fixture.keyHash(negative.case)),
        label
      ) { error in
        let refused = error as? KaigiProofErrorV1
        XCTAssertEqual(refused?.code.rawValue, negative.code, "\(label): \(error)")
        XCTAssertFalse(refused?.message.isEmpty ?? true, label)
      }
    }
  }

  func testBlindingsAreOwnedRedactedAndCleared() throws {
    let first = try KaigiBlindingV1.generate()
    let second = try KaigiBlindingV1.generate()
    let copy = try first.exportCopy()
    XCTAssertEqual(copy.count, 32)
    XCTAssertNotEqual(copy, try second.exportCopy())
    XCTAssertEqual("\(first)", "KaigiBlindingV1([REDACTED])")
    XCTAssertEqual(try KaigiBlindingV1(bytes: copy).exportCopy(), copy)
    XCTAssertFalse(first.storage.clearedForTest)
    first.close()
    XCTAssertTrue(first.storage.clearedForTest)
    try assertRefused(.invalidInput) { try first.exportCopy() }
    let statement = try Fixture.load().statement("create")
    try assertRefused(.invalidInput) { try KaigiProofsV1.prove(statement, blinding: first) }
    for count in [0, 31, 33] {
      try assertRefused(.invalidInput) { try KaigiBlindingV1(bytes: Data(count: count)) }
    }
  }

  func testNativeCodeRefusesAnUnusableBlinding() throws {
    let statement = try Fixture.load().statement("create")
    for byte in [UInt8.min, .max] {
      let blinding = try KaigiBlindingV1(bytes: Data(repeating: byte, count: 32))
      try assertRefused(.invalidInput) { try KaigiProofsV1.derive(statement, blinding: blinding) }
    }
  }

  func testAWrongBlindingFailsBeforeProving() throws {
    let fixture = try Fixture.load()
    let wrong = try KaigiBlindingV1(bytes: hex(fixture.wrong_blinding))
    for (name, stored) in [("leave", "activeCommitment"), ("end", "hostCommitment"), ("usage", "hostCommitment")] {
      XCTAssertThrowsError(try fixture.build(name, blinding: wrong), name) { error in
        let refused = error as? KaigiProofErrorV1
        XCTAssertEqual(refused?.code, .blindingMismatch, "\(error)")
        XCTAssertEqual(refused?.message.contains(stored), true, "\(error)")
      }
    }
  }

  func testStateThatCannotSupportTheActionIsRefused() throws {
    let fixture = try Fixture.load()
    let joined = try fixture.joined()
    let uncommittedHost = try fixture.state(subject: fixture.host_id, sequence: 0, commitment: nil)
    try assertRefused(.invalidStatement) { try KaigiStatementV1.join(joined) }
    try assertRefused(.invalidStatement) { try KaigiStatementV1.leave(fixture.invited()) }
    try assertRefused(.invalidStatement) { try KaigiStatementV1.hostEnd(joined) }
    try assertRefused(.invalidStatement) { try KaigiStatementV1.usage(joined, durationMs: 1, billedGas: 0) }
    try assertRefused(.invalidStatement) { try KaigiStatementV1.hostEnd(uncommittedHost) }
  }

  func testParticipationBecomesCallState() throws {
    let fixture = try Fixture.load()
    let network = try fixture.network()
    func read(_ changes: [String: Any?] = [:], host: String? = nil) throws -> KaigiCallStateV1 {
      var fields = try fixture.participation()
      for (name, value) in changes { fields[name] = value }
      return try KaigiCallStateV1.fromParticipation(
        networkID: network, participation: JSONSerialization.data(withJSONObject: fields), hostID: host)
    }
    XCTAssertEqual(try read(), try fixture.joined())
    let invited: [String: Any?] = ["host_account_id": nil, "active_commitment_hex": nil]
    XCTAssertEqual(try read(invited, host: fixture.host_id), try fixture.invited())
    try assertRefused(.invalidStatement) { try read(invited) }
    try assertRefused(.invalidStatement) { try read(host: fixture.successor_id) }
    try assertRefused(.invalidStatement) { try read(["status": "ended"]) }
    try assertRefused(.invalidStatement) { try read(["privacy_mode": "transparent"]) }
    try assertRefused(.invalidStatement) { try read(["sequence": nil]) }
    try assertRefused(.invalidStatement) {
      try read(["roster_root_hex": String(repeating: "AB", count: 32)])
    }
    try assertRefused(.invalidStatement) { try read(["segments_recorded": 4_294_967_296]) }
    for text in ["[]", "{"] {
      try assertRefused(.invalidStatement) {
        try KaigiCallStateV1.fromParticipation(networkID: network, participation: Data(text.utf8))
      }
    }
  }

  func testStaleRejectionsAreARetrySignal() throws {
    let fixture = try Fixture.load()
    XCTAssertEqual(
      KaigiStaleStateV1.fromRejection("Invalid: \(fixture.stale_roster_root_error)."), .rosterRoot)
    let failure = NSError(
      domain: "submission", code: 1,
      userInfo: [NSLocalizedDescriptionKey: fixture.stale_usage_context_error])
    XCTAssertEqual(KaigiStaleStateV1.fromRejection(failure), .usageContext)
    XCTAssertNil(KaigiStaleStateV1.fromRejection("proof verification failed"))
  }

  private func assertRefused<T>(
    _ code: KaigiProofErrorCodeV1, line: UInt = #line, _ action: () throws -> T
  ) throws {
    XCTAssertThrowsError(try action(), line: line) {
      XCTAssertEqual(($0 as? KaigiProofErrorV1)?.code, code, "\($0)", line: line)
    }
  }

  /// Split an instruction into its proof and the same instruction around another proof.
  private func replacingProof(
    _ instruction: any KaigiInstructionV1, with proof: Data
  ) throws -> (Data, any KaigiInstructionV1) {
    func swap(_ value: KaigiPrivacyArtifactsV1?) throws -> (Data, KaigiPrivacyArtifactsV1) {
      let value = try XCTUnwrap(value)
      return (
        value.proof,
        try KaigiPrivacyArtifactsV1(
          commitment: value.commitment, nullifier: value.nullifier, rosterRoot: value.rosterRoot,
          proof: proof)
      )
    }
    switch instruction {
    case let create as CreateKaigiInstructionV1:
      let (old, new) = try swap(create.privacyArtifacts)
      return (old, try CreateKaigiInstructionV1(call: create.call, privacyArtifacts: new))
    case let join as JoinKaigiInstructionV1:
      let (old, new) = try swap(join.privacyArtifacts)
      return (old, try JoinKaigiInstructionV1(
        callID: join.callID, participant: join.participant, privacyArtifacts: new))
    case let leave as LeaveKaigiInstructionV1:
      let (old, new) = try swap(leave.privacyArtifacts)
      return (old, try LeaveKaigiInstructionV1(
        callID: leave.callID, participant: leave.participant, privacyArtifacts: new))
    case let end as EndKaigiInstructionV1:
      let (old, new) = try swap(end.privacyArtifacts)
      return (old, EndKaigiInstructionV1(
        callID: end.callID, endedAtMs: end.endedAtMs, privacyArtifacts: new))
    default:
      let usage = try XCTUnwrap(instruction as? RecordKaigiUsageInstructionV1)
      let privacy = try XCTUnwrap(usage.privacy)
      return (privacy.proof, try RecordKaigiUsageInstructionV1(
        callID: usage.callID, durationMs: usage.durationMs, billedGas: usage.billedGas,
        privacy: KaigiUsagePrivacyV1(commitment: privacy.commitment, proof: proof)))
    }
  }
}

private func hex(_ value: String) throws -> Data { try XCTUnwrap(Data(hexString: value)) }

/// The private-proof fixture written by `crates/iroha_core_zk/examples/kaigi_sdk_fixtures.rs`.
private struct Fixture: Decodable {
  struct Case: Decodable {
    let name: String
    let statement: Data
    let commitment: String
    let nullifier: String
    let pre_roster_root: String
    let proof: Data
    let instruction: Data

    func outputs() throws -> KaigiProofOutputsV1 {
      try KaigiProofOutputsV1(
        commitment: KaigiAuthorizationScalarV1(bytes: hex(commitment)),
        nullifier: KaigiAuthorizationScalarV1(bytes: hex(nullifier)),
        preRosterRoot: KaigiHashV1(bytes: hex(pre_roster_root)))
    }
    func artifacts() throws -> KaigiProofArtifactsV1 {
      KaigiProofArtifactsV1(outputs: try outputs(), proof: proof)
    }
  }
  struct Negative: Decodable {
    let `case`: String
    let name: String
    let code: Int32
    let statement: Data?
    let outputs: Data?
    let proof: Data?
    let key_hash: Data?
  }

  let network_id: String
  let domain_id: String
  let call_name: String
  let host_id: String
  let participant_id: String
  let successor_id: String
  let host_blinding: String
  let participant_blinding: String
  let wrong_blinding: String
  let participation_sequence: UInt64
  let segment_index: UInt32
  let duration_ms: UInt64
  let billed_gas: UInt64
  let ended_at_ms: UInt64
  let authorization_key_hash: String
  let usage_key_hash: String
  let stale_roster_root_error: String
  let stale_usage_context_error: String
  let cases: [Case]
  let negatives: [Negative]

  static func load() throws -> Fixture {
    let root = URL(fileURLWithPath: #filePath)
      .deletingLastPathComponent().deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent()
    let bytes = try Data(contentsOf: root.appendingPathComponent("fixtures/kaigi/private_proofs_v1.json"))
    return try JSONDecoder().decode(Fixture.self, from: bytes)
  }

  func item(_ name: String) throws -> Case { try XCTUnwrap(cases.first { $0.name == name }) }
  func network() throws -> NetworkId { try NetworkId(bytes: hex(network_id)) }
  func call() throws -> KaigiIdV1 { try KaigiIdV1(domainID: domain_id, callName: call_name) }
  func keyHash(_ name: String) throws -> Data {
    try hex(name == "usage" ? usage_key_hash : authorization_key_hash)
  }
  func blinding(_ name: String) throws -> KaigiBlindingV1 {
    try KaigiBlindingV1(
      bytes: hex(name == "join" || name == "leave" ? participant_blinding : host_blinding))
  }

  func state(subject: String, sequence: UInt64, commitment: String?) throws -> KaigiCallStateV1 {
    try KaigiCallStateV1(
      networkID: network(), callID: call(), hostID: host_id, subjectID: subject,
      participationSequence: sequence, authorizationRoot: KaigiHashV1(bytes: hex(item("end").pre_roster_root)),
      segmentIndex: segment_index,
      activeCommitment: commitment.map { try KaigiAuthorizationScalarV1(bytes: hex($0)) })
  }
  func invited() throws -> KaigiCallStateV1 {
    try state(subject: participant_id, sequence: participation_sequence, commitment: nil)
  }
  func joined() throws -> KaigiCallStateV1 {
    try state(
      subject: participant_id, sequence: participation_sequence, commitment: item("join").commitment)
  }
  func hosting() throws -> KaigiCallStateV1 {
    try state(subject: host_id, sequence: 0, commitment: item("create").commitment)
  }

  func participation() throws -> [String: Any] {
    [
      "call_id": "\(domain_id):\(call_name)", "privacy_mode": "private", "status": "active",
      "expires_at_ms": 1, "is_host": false, "active": true, "admission_granted": false,
      "original_account_id": participant_id, "host_account_id": host_id,
      "sequence": participation_sequence, "active_commitment_hex": try item("join").commitment,
      "roster_root_hex": try item("end").pre_roster_root, "segments_recorded": segment_index,
    ]
  }

  func statement(_ name: String) throws -> KaigiStatementV1 {
    switch name {
    case "create": return try .hostCreate(networkID: network(), callID: call(), hostID: host_id)
    case "join": return try .join(invited())
    case "leave": return try .leave(joined())
    case "end": return try .hostEnd(hosting())
    default: return try .usage(hosting(), durationMs: duration_ms, billedGas: billed_gas)
    }
  }

  func build(_ name: String, blinding: KaigiBlindingV1) throws -> any KaigiInstructionV1 {
    switch name {
    case "create":
      return try KaigiPrivateCallsV1.create(
        networkID: network(), callID: call(), hostID: host_id, blinding: blinding)
    case "join": return try KaigiPrivateCallsV1.join(invited(), blinding: blinding)
    case "leave":
      return try KaigiPrivateCallsV1.leave(joined(), blinding: blinding, participant: successor_id)
    case "end":
      return try KaigiPrivateCallsV1.end(hosting(), blinding: blinding, endedAtMs: ended_at_ms)
    default:
      return try KaigiPrivateCallsV1.recordUsage(
        hosting(), blinding: blinding, durationMs: duration_ms, billedGas: billed_gas)
    }
  }
}
