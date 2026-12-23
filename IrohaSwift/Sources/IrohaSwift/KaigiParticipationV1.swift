import Foundation

/// An account's own standing in one call, read from one committed state.
///
/// `ToriiClient.getKaigiCallParticipation` returns it for the account that signs the read. When
/// `KaigiStaleStateV1` recognizes a rejection, read it again and build a new instruction.
public struct KaigiParticipationV1: Equatable, Sendable {
  private let networkID: NetworkId
  private let response: Data
  private let instance: KaigiHashV1?
  /// Call that this standing belongs to.
  public let callID: KaigiIdV1
  /// The account's original identity, which stays the same across rekeys.
  public let originalAccountID: String
  public let status: KaigiCallStatusV1
  /// Whether the account is the host.
  public let isHost: Bool
  /// Whether the account is the host or joined, and the call is live.
  public let isActive: Bool
  /// Whether the room policy lets the account try to join now.
  public let admissionGranted: Bool
  /// The account's own open deposit in a typed call.
  public let deposit: KaigiDepositV1?

  /// Accept only the standing of `originalAccountID` in `callID`.
  init(networkID: NetworkId, callID: KaigiIdV1, originalAccountID: String, response: Data) throws {
    let expected = try kaigiCanonicalAccountID(originalAccountID, field: "original account")
    self = try readKaigiAnswerV1(response, "participation", as: StandingJSON.self) { fields in
      guard try kaigiAnswerCallIDV1(fields.callID) == callID else {
        throw KaigiProofErrorV1.invalidStatement("the participation belongs to another call")
      }
      guard
        try CanonicalNorito.encodeCompactAccountId(
          kaigiCanonicalAccountID(fields.originalAccountID, field: "original_account_id"))
          == CanonicalNorito.encodeCompactAccountId(expected)
      else {
        let named = fields.originalAccountID
        throw KaigiProofErrorV1(
          code: .invalidStatement,
          message: "the call knows this member as \(named); "
            + "pass it as the original account if it is a former ID of yours",
          namedAccountID: named)
      }
      return Self(networkID: networkID, callID: callID, fields: fields, response: response)
    }
  }

  private init(networkID: NetworkId, callID: KaigiIdV1, fields: StandingJSON, response: Data) {
    self.networkID = networkID
    self.response = response
    self.callID = callID
    instance = fields.instance
    originalAccountID = fields.originalAccountID
    status = fields.status
    isHost = fields.isHost
    isActive = fields.isActive
    admissionGranted = fields.admissionGranted
    deposit = fields.deposit
  }

  /// State that join, leave, end and usage of an active private call bind.
  ///
  /// The ledger names the host only to its participants, so a first join passes the `hostID` from
  /// the invitation.
  public func callState(hostID: String? = nil) throws -> KaigiCallStateV1 {
    try .fromParticipation(networkID: networkID, participation: response, hostID: hostID)
  }

  /// The run of a typed call that deposits, vouchers and claims name.
  public func callInstance() throws -> KaigiCallInstanceV1 {
    try kaigiCallInstanceV1(networkID: networkID, callID: callID, instance: instance)
  }

  private struct StandingJSON: Decodable {
    let callID: String
    let originalAccountID: String
    let status: KaigiCallStatusV1
    let isHost: Bool
    let isActive: Bool
    let admissionGranted: Bool
    let instance: KaigiHashV1?
    let deposit: KaigiDepositV1?

    init(from decoder: Decoder) throws {
      let fields = try decoder.container(keyedBy: KaigiJSONKeyV1.self)
      callID = try fields.value("call_id")
      originalAccountID = try fields.value("original_account_id")
      status = try fields.value("status")
      isHost = try fields.value("is_host")
      isActive = try fields.value("active")
      admissionGranted = try fields.value("admission_granted")
      instance = try fields.kaigiInstance()
      deposit = try fields.optional("deposit", as: KaigiDepositJSONV1.self)?.deposit
    }
  }
}
