import Foundation

/// Stable failure class of a Kaigi operation, shared by every SDK.
public enum KaigiProofErrorCodeV1: Int32, CaseIterable, Sendable {
  case invalidInput = -701
  case invalidStatement = -702
  case blindingMismatch = -703
  case proofRejected = -704
  case keyMismatch = -705
  case unavailable = -706
  case internalFailure = -707
}

/// A refused Kaigi operation. The text never contains a secret.
public struct KaigiProofErrorV1: Error, Equatable, LocalizedError, Sendable {
  public let code: KaigiProofErrorCodeV1
  public let message: String
  /// The account that a participation answer named instead of the requested one, and nil for
  /// every other refusal.
  public let namedAccountID: String?
  public var errorDescription: String? { message }

  init(code: KaigiProofErrorCodeV1, message: String, namedAccountID: String? = nil) {
    self.code = code
    self.message = message
    self.namedAccountID = namedAccountID
  }

  static func invalidStatement(_ message: String) -> Self {
    Self(code: .invalidStatement, message: message)
  }
}

/// Retry signal: the proof was valid, but the call state it binds has changed.
/// Read the call state again and build a new instruction.
public enum KaigiStaleStateV1: String, CaseIterable, Sendable {
  /// An end proof binds a roster root that has changed. A typed call never reports this.
  case rosterRoot = "roster root differs from authenticated call state"
  /// A usage proof binds a root or segment that has changed.
  case usageContext =
    "Kaigi usage differs from authenticated call, host, root, segment or billed tuple"

  /// The stable ledger text of this rejection.
  public var rejection: String { rawValue }

  /// The stale state named by a transaction rejection, or nil for any other refusal.
  public static func fromRejection(_ rejection: String) -> Self? {
    allCases.first { rejection.contains($0.rejection) }
  }

  /// The stale state named by the description of a submission failure, or nil.
  public static func fromRejection(_ failure: any Error) -> Self? {
    fromRejection(failure.localizedDescription) ?? fromRejection(String(describing: failure))
  }
}

/// A 32-byte Kaigi secret in a buffer that `close` clears.
final class KaigiSecretStorageV1: @unchecked Sendable {
  static let byteCount = 32
  private let label: String
  private let lock = NSLock()
  private let storage = UnsafeMutableRawBufferPointer.allocate(byteCount: byteCount, alignment: 1)
  private var closed = false

  init(bytes: Data, label: String) throws {
    self.label = label
    guard bytes.count == Self.byteCount else {
      throw KaigiProofErrorV1(
        code: .invalidInput, message: "\(label) must contain exactly \(Self.byteCount) bytes")
    }
    storage.copyBytes(from: bytes)
  }

  /// Let `sample` fill the buffer, so the secret has no other copy.
  init(label: String, sampling sample: (UnsafeMutableRawBufferPointer) throws -> Void) throws {
    self.label = label
    try sample(storage)
  }

  func close() {
    lock.lock()
    defer { lock.unlock() }
    clear()
    closed = true
  }

  deinit {
    clear()
    storage.deallocate()
  }

  func borrow<T>(_ action: (UnsafeRawBufferPointer) throws -> T) throws -> T {
    lock.lock()
    defer { lock.unlock() }
    guard !closed else {
      throw KaigiProofErrorV1(code: .invalidInput, message: "Kaigi \(label) is closed")
    }
    return try action(UnsafeRawBufferPointer(storage))
  }

  private func clear() {
    #if canImport(Darwin)
    memset_s(storage.baseAddress!, storage.count, 0, storage.count)
    #else
    explicit_bzero(storage.baseAddress!, storage.count)
    #endif
  }

  /// Whether the owned buffer holds only zeros.
  var clearedForTest: Bool {
    lock.lock()
    defer { lock.unlock() }
    return storage.allSatisfy { $0 == 0 }
  }
}

/// The private opening of one participation, held in a buffer that `close` clears.
///
/// The same opening joins and leaves, or creates, bills and ends a call. Keep its exported bytes
/// under owner-only custody until the participation is over. Builders borrow it; the owner closes
/// it. Native code refuses a value that is not a canonical nonzero field element.
public final class KaigiBlindingV1: Sendable, CustomStringConvertible {
  /// Exact width of the canonical little-endian Pasta Fp encoding.
  public static let byteCount = KaigiSecretStorageV1.byteCount
  let storage: KaigiSecretStorageV1

  public init(bytes: Data) throws {
    storage = try KaigiSecretStorageV1(bytes: bytes, label: "blinding")
  }

  private init(sampling native: KaigiProofNativeV1) throws {
    storage = try KaigiSecretStorageV1(label: "blinding", sampling: native.generateBlinding(into:))
  }

  /// Sample a new opening from the operating system's random source.
  public static func generate() throws -> KaigiBlindingV1 {
    try KaigiBlindingV1(sampling: KaigiProofNativeV1.shared())
  }

  /// Return a copy for private storage. The caller clears it after use.
  public func exportCopy() throws -> Data { try storage.borrow { Data($0) } }

  /// Clear the opening. Later use fails.
  public func close() { storage.close() }

  public var description: String { "KaigiBlindingV1([REDACTED])" }
}

/// Certified state of one account in one private call.
///
/// `subjectID` is the account's original identity, which stays the same across rekeys. The host's
/// sequence is zero and its commitment is the one stored at creation. A participant has a
/// commitment only while joined.
public struct KaigiCallStateV1: Equatable, Sendable {
  public let networkID: NetworkId
  public let callID: KaigiIdV1
  public let hostID: String
  public let subjectID: String
  public let participationSequence: UInt64
  /// Digest that the host's end and usage proofs bind: the current roster root of a baseline call,
  /// or the constant instance hash of a typed call. Torii reports either one as `roster_root_hex`.
  public let authorizationRoot: KaigiHashV1
  public let segmentIndex: UInt32
  public let activeCommitment: KaigiAuthorizationScalarV1?
  /// Whether this state belongs to the original host.
  public let isHost: Bool

  public init(
    networkID: NetworkId,
    callID: KaigiIdV1,
    hostID: String,
    subjectID: String,
    participationSequence: UInt64,
    authorizationRoot: KaigiHashV1,
    segmentIndex: UInt32,
    activeCommitment: KaigiAuthorizationScalarV1? = nil
  ) throws {
    self.networkID = networkID
    self.callID = callID
    self.hostID = try kaigiCanonicalAccountID(hostID, field: "host")
    self.subjectID = try kaigiCanonicalAccountID(subjectID, field: "subject")
    self.participationSequence = participationSequence
    self.authorizationRoot = authorizationRoot
    self.segmentIndex = segmentIndex
    self.activeCommitment = activeCommitment
    isHost = try CanonicalNorito.encodeCompactAccountId(self.hostID)
      == CanonicalNorito.encodeCompactAccountId(self.subjectID)
  }

  /// Read the `/v1/kaigi/calls/{call_id}/participation` response of an active private call.
  ///
  /// The ledger names the host only to its participants, so a first join passes the `hostID` from
  /// the invitation.
  public static func fromParticipation(
    networkID: NetworkId, participation: Data, hostID: String? = nil
  ) throws -> Self {
    try readKaigiAnswerV1(participation, "participation", as: ParticipationJSON.self) { fields in
      guard fields.privacy_mode == "private", fields.status == "active" else {
        throw KaigiProofErrorV1.invalidStatement("private proofs need an active private call")
      }
      guard let host = fields.host_account_id ?? hostID else {
        throw KaigiProofErrorV1.invalidStatement("hostID is required until the account has joined")
      }
      if let hostID {
        guard
          try CanonicalNorito.encodeCompactAccountId(host)
            == CanonicalNorito.encodeCompactAccountId(hostID)
        else { throw KaigiProofErrorV1.invalidStatement("hostID differs from the certified host") }
      }
      return try Self(
        networkID: networkID,
        callID: kaigiAnswerCallIDV1(fields.call_id),
        hostID: host,
        subjectID: fields.original_account_id,
        participationSequence: fields.sequence,
        authorizationRoot: KaigiHashV1(bytes: kaigiAnswerHex32V1(fields.roster_root_hex)),
        segmentIndex: fields.segments_recorded,
        activeCommitment: fields.active_commitment_hex.map {
          try KaigiAuthorizationScalarV1(bytes: kaigiAnswerHex32V1($0))
        }
      )
    }
  }

  private struct ParticipationJSON: Decodable {
    let call_id: String
    let privacy_mode: String
    let status: String
    let original_account_id: String
    let host_account_id: String?
    let sequence: UInt64
    let active_commitment_hex: String?
    let roster_root_hex: String
    let segments_recorded: UInt32
  }

  func storedCommitment(missing message: String) throws -> Data {
    guard let activeCommitment else { throw KaigiProofErrorV1.invalidStatement(message) }
    return activeCommitment.bytes
  }

  func hostCommitment() throws -> Data {
    guard isHost else {
      throw KaigiProofErrorV1.invalidStatement("only the host ends a call or records its usage")
    }
    return try storedCommitment(missing: "host state lacks the commitment stored at creation")
  }
}

/// The canonical public statement of one private action.
public struct KaigiStatementV1: Equatable, Sendable {
  private static let schemaName = "iroha_core_zk::kaigi_client_v1::KaigiStatementV1"
  /// Canonical Norito frame that proving and verification take.
  public let frame: Data

  private init(
    networkID: NetworkId, callID: KaigiIdV1, hostID: String, tag: UInt32, fields: [Data]
  ) throws {
    var action = CompactNoritoWriter()
    action.writeBytes(CompactNorito.encodeUInt32(tag))
    for field in fields { action.writeField(field) }
    var statement = CompactNoritoWriter()
    statement.writeField(networkID.bytes)
    statement.writeField(KaigiInstructionNoritoV1.kaigiID(callID))
    statement.writeField(
      try CanonicalNorito.encodeCompactAccountId(kaigiCanonicalAccountID(hostID, field: "host")))
    statement.writeField(action.data)
    frame = noritoEncode(
      typeName: Self.schemaName, payload: statement.data, flags: NoritoHeader.compactLen)
  }

  private init(_ state: KaigiCallStateV1, tag: UInt32, fields: [Data]) throws {
    try self.init(
      networkID: state.networkID, callID: state.callID, hostID: state.hostID, tag: tag,
      fields: fields)
  }

  /// State the creation of a call with an empty roster.
  public static func hostCreate(networkID: NetworkId, callID: KaigiIdV1, hostID: String) throws -> Self {
    try Self(networkID: networkID, callID: callID, hostID: hostID, tag: 0, fields: [])
  }

  /// State a join at the next certified participation sequence.
  public static func join(_ state: KaigiCallStateV1) throws -> Self {
    guard state.activeCommitment == nil else {
      throw KaigiProofErrorV1.invalidStatement("this account already takes part in the call")
    }
    return try Self(state, tag: 1, fields: subject(state))
  }

  /// State a leave of the current participation.
  public static func leave(_ state: KaigiCallStateV1) throws -> Self {
    let stored = try state.storedCommitment(missing: "this account does not take part in the call")
    return try Self(state, tag: 2, fields: subject(state) + [stored])
  }

  /// State the end of a call by its host.
  public static func hostEnd(_ state: KaigiCallStateV1) throws -> Self {
    try Self(state, tag: 3, fields: [state.authorizationRoot.bytes, state.hostCommitment()])
  }

  /// State the next usage segment recorded by the host.
  public static func usage(_ state: KaigiCallStateV1, durationMs: UInt64, billedGas: UInt64) throws -> Self {
    try Self(
      state, tag: 4,
      fields: [
        state.authorizationRoot.bytes, CompactNorito.encodeUInt32(state.segmentIndex),
        CompactNorito.encodeUInt64(durationMs), CompactNorito.encodeUInt64(billedGas),
        state.hostCommitment(),
      ])
  }

  private static func subject(_ state: KaigiCallStateV1) throws -> [Data] {
    [
      try CanonicalNorito.encodeCompactAccountId(state.subjectID),
      CompactNorito.encodeUInt64(state.participationSequence),
    ]
  }
}
