import CryptoKit
import XCTest

@testable import IrohaSwift

/// The two reads of a Kaigi call: the public view and an account's own standing.
final class KaigiParticipationV1Tests: XCTestCase {
  private let seed = Data(repeating: 0x41, count: 32)
  private let timestampMs: UInt64 = 4_102_444_801_000
  private let nonce = "swift-kaigi-participation"
  private let root = Data(repeating: 0xAB, count: 32)

  override func tearDown() {
    StubURLProtocol.handler = nil
    super.tearDown()
  }

  func testReadIsOneSignedGetOfOnePathSegment() async throws {
    var requests: [URLRequest] = []
    let participation = try await read(try baseline()) { requests.append($0) }

    XCTAssertEqual(requests.count, 1)
    let request = try XCTUnwrap(requests.first)
    XCTAssertEqual(request.httpMethod, "GET")
    XCTAssertEqual(
      request.url?.absoluteString,
      "https://torii.example/v1/kaigi/calls/"
        + "wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1/participation")
    XCTAssertNil(request.httpBody)
    let member = try account(seed)
    XCTAssertEqual(
      request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerAccount),
      try AccountAddress.parseEncoded(member).canonicalHex())
    XCTAssertEqual(
      request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerTimestampMs), "\(timestampMs)")
    XCTAssertEqual(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerNonce), nonce)
    let signature = try XCTUnwrap(
      request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature)
        .flatMap { Data(base64Encoded: $0) })
    let message = try ToriiCanonicalRequest.signatureMessage(
      networkId: TestNetworkIds.canonical, method: "GET", url: XCTUnwrap(request.url), body: Data(),
      timestampMs: timestampMs, nonce: nonce)
    let publicKey = try Curve25519.Signing.PrivateKey(rawRepresentation: seed).publicKey
    XCTAssertTrue(publicKey.isValidSignature(signature, for: message))
    XCTAssertEqual(participation.callID, try callID())
  }

  func testCallViewIsOneUnsignedGetOfTheRequestedCall() async throws {
    func body(_ changes: [String: Any?] = [:]) throws -> Data {
      try changed(
        [
          "call_id": "wonderland.universal:朝会:team/1", "status": "active",
          "metadata": ["weight": 0.5], "roster_root_hex": String(repeating: "01", count: 32),
          "instance_hex": root.hexEncodedString(),
        ], changes)
    }
    var requests: [URLRequest] = []
    let call = try await torii(body(), observing: { requests.append($0) }).getKaigiCall(
      callID: callID())
    XCTAssertEqual(call.callID, try callID())
    XCTAssertEqual(call.status, .active)
    XCTAssertNil(call.tariff)
    XCTAssertEqual(try call.callInstance().instance.bytes, root)
    XCTAssertEqual(requests.count, 1)
    let request = try XCTUnwrap(requests.first)
    XCTAssertEqual(request.httpMethod, "GET")
    XCTAssertEqual(
      request.url?.absoluteString,
      "https://torii.example/v1/kaigi/calls/"
        + "wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1")
    XCTAssertNil(request.httpBody)
    XCTAssertNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerAccount))
    XCTAssertNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))

    let refused: [[String: Any?]] = [
      ["call_id": "wonderland.universal:other"], ["status": "paused"], ["status": nil],
      ["tariff": NSNull()], ["instance_hex": NSNull()],
    ]
    for change in refused {
      do {
        _ = try await torii(body(change)).getKaigiCall(callID: callID())
        XCTFail("accepted \(change)")
      } catch let error as KaigiProofErrorV1 {
        XCTAssertEqual(error.code, .invalidStatement, "\(change)")
      }
    }
    do {
      _ = try await torii(Data("{}".utf8), status: 404).getKaigiCall(callID: callID())
      XCTFail("accepted a missing call")
    } catch let error as ToriiClientError {
      XCTAssertEqual(error.status, 404)
    }
  }

  func testBaselinePrivateCallYieldsItsProofState() async throws {
    let member = try account(seed)
    let host = try account(Data(repeating: 0x42, count: 32))
    let joined = try await read(try baseline())
    XCTAssertEqual(joined.originalAccountID, member)
    XCTAssertEqual(joined.status, .active)
    XCTAssertTrue(joined.isActive)
    XCTAssertNil(joined.deposit)
    assertInvalidStatement { _ = try joined.callInstance() }
    XCTAssertFalse(joined.isHost)
    XCTAssertFalse(joined.admissionGranted)
    XCTAssertEqual(
      try joined.callState(),
      try KaigiCallStateV1(
        networkID: TestNetworkIds.canonical, callID: callID(), hostID: host, subjectID: member,
        participationSequence: 3, authorizationRoot: KaigiHashV1(bytes: root), segmentIndex: 2,
        activeCommitment: KaigiAuthorizationScalarV1(bytes: Data([5]) + Data(repeating: 0, count: 31))))

    let invited = try await read(
      try baseline([
        "active": false, "admission_granted": true, "sequence": 1,
        "host_account_id": nil, "active_commitment_hex": nil,
      ]))
    XCTAssertTrue(invited.admissionGranted)
    XCTAssertNil(try invited.callState(hostID: host).activeCommitment)
    assertInvalidStatement { _ = try invited.callState() }
  }

  func testTypedCallYieldsItsInstance() async throws {
    let expected = try KaigiCallInstanceV1(
      networkID: TestNetworkIds.canonical, callID: callID(), instance: KaigiHashV1(bytes: root))
    for privacy in ["transparent", "private"] {
      let participation = try await read(try typed(["privacy_mode": privacy]))
      XCTAssertEqual(try participation.callInstance(), expected)
    }
    let ended = try await read(try typed(["status": "ended", "active": false]))
    XCTAssertEqual(ended.status, .ended)
    assertInvalidStatement { _ = try ended.callState() }
  }

  func testAnswerForAnotherCallOrAccountIsRefused() async throws {
    let host = try account(Data(repeating: 0x42, count: 32))
    let changes: [[String: Any?]] = [
      ["call_id": "wonderland.universal:other"],
      ["original_account_id": host],
      ["original_account_id": "alice@universal"],
      ["original_account_id": nil],
      ["status": "paused"],
      ["is_host": "false"],
    ]
    for change in changes {
      do {
        _ = try await read(try baseline(change))
        XCTFail("accepted \(change)")
      } catch let error as KaigiProofErrorV1 {
        XCTAssertEqual(error.code, .invalidStatement, "\(change)")
      }
    }
  }

  func testRefusalNamesTheAccountThatTheAnswerNamed() async throws {
    let host = try account(Data(repeating: 0x42, count: 32))
    do {
      _ = try await read(try baseline(["original_account_id": host]))
      XCTFail("accepted another account")
    } catch let error as KaigiProofErrorV1 {
      XCTAssertEqual(error.code, .invalidStatement)
      XCTAssertEqual(error.namedAccountID, host)
      XCTAssertEqual(
        error.localizedDescription,
        "the call knows this member as \(host); "
          + "pass it as the original account if it is a former ID of yours")
    }
    do {
      _ = try await read(
        try baseline(["call_id": "wonderland.universal:other", "original_account_id": host]))
      XCTFail("accepted another call")
    } catch let error as KaigiProofErrorV1 {
      XCTAssertNil(error.namedAccountID)
    }
  }

  func testRekeyedAccountNamesTheIdentityItWasCreatedWith() async throws {
    let host = try account(Data(repeating: 0x42, count: 32))
    let body = try baseline(["original_account_id": host, "is_host": true, "sequence": 0])
    let participation = try await read(body, originalAccountID: host)
    XCTAssertEqual(participation.originalAccountID, host)
    XCTAssertTrue(try participation.callState().isHost)

    do {
      _ = try await read(body, originalAccountID: "alice@universal") { _ in
        XCTFail("request must fail before dispatch")
      }
      XCTFail("accepted an alias as an original account")
    } catch is KaigiV1Error {}
  }

  func testMissingCallRefusedSignatureAndOversizedAnswerDiffer() async throws {
    for status in [401, 403, 404] {
      do {
        _ = try await read(Data("{}".utf8), status: status)
        XCTFail("accepted status \(status)")
      } catch let error as ToriiClientError {
        XCTAssertEqual(error.status, status)
      }
    }
    do {
      _ = try await read(try baseline() + Data(repeating: 0x20, count: 65_536))
      XCTFail("accepted an oversized answer")
    } catch let ToriiClientError.invalidPayload(reason) {
      XCTAssertTrue(reason.contains("65536-byte limit"), reason)
    }
  }

  private func assertInvalidStatement(_ action: () throws -> Void) {
    XCTAssertThrowsError(try action()) { error in
      XCTAssertEqual((error as? KaigiProofErrorV1)?.code, .invalidStatement, "\(error)")
    }
  }

  private func callID() throws -> KaigiIdV1 {
    try KaigiIdV1(domainID: "wonderland.universal", callName: "朝会:team/1")
  }

  private func account(_ seed: Data) throws -> String {
    try Keypair(privateKeyBytes: seed).accountId(networkPrefix: AccountId.defaultNetworkPrefix)
  }

  private func typed(_ changes: [String: Any?] = [:]) throws -> Data {
    try changed(
      [
        "call_id": "wonderland.universal:朝会:team/1", "privacy_mode": "transparent",
        "status": "active", "expires_at_ms": 1_700_000_600_000, "is_host": false, "active": true,
        "admission_granted": false, "original_account_id": try account(seed),
        "host_account_id": try account(Data(repeating: 0x42, count: 32)),
        "roster_root_hex": root.hexEncodedString(), "instance_hex": root.hexEncodedString(),
        "segments_recorded": 0,
      ], changes)
  }

  /// A JSON answer with some fields changed; a nil field is absent.
  private func changed(_ fields: [String: Any], _ changes: [String: Any?]) throws -> Data {
    var fields = fields
    for (name, value) in changes { fields[name] = value }
    return try JSONSerialization.data(withJSONObject: fields)
  }

  private func baseline(_ changes: [String: Any?] = [:]) throws -> Data {
    let fields: [String: Any?] = [
      "privacy_mode": "private", "sequence": 3, "segments_recorded": 2, "instance_hex": nil,
      "active_commitment_hex": "05" + String(repeating: "00", count: 31),
    ]
    return try typed(fields.merging(changes) { $1 })
  }

  private func read(
    _ body: Data, status: Int = 200, originalAccountID: String? = nil,
    observing observe: @escaping (URLRequest) -> Void = { _ in }
  ) async throws -> KaigiParticipationV1 {
    try await torii(body, status: status, observing: observe).getKaigiCallParticipation(
      callID: callID(),
      canonicalAuth: ToriiCanonicalRequestAuth(accountId: account(seed), privateKey: seed),
      originalAccountID: originalAccountID)
  }

  private func torii(
    _ body: Data, status: Int = 200,
    observing observe: @escaping (URLRequest) -> Void = { _ in }
  ) -> ToriiClient {
    StubURLProtocol.handler = { request in
      observe(request)
      let response = HTTPURLResponse(
        url: request.url!, statusCode: status, httpVersion: nil,
        headerFields: ["Content-Type": "application/json"])!
      return (response, body)
    }
    let configuration = URLSessionConfiguration.ephemeral
    configuration.protocolClasses = [StubURLProtocol.self]
    return ToriiClient(
      baseURL: URL(string: "https://torii.example")!,
      session: URLSession(configuration: configuration),
      localSigningContext: ToriiLocalSigningContext(networkId: TestNetworkIds.canonical),
      canonicalRequestFreshness: ToriiCanonicalRequestFreshness(
        timestampMs: { [timestampMs] in timestampMs }, nonce: { [nonce] in nonce }))
  }
}
