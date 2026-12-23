import Foundation

/// Public values derived from a statement and its private opening.
/// `nullifier` is the usage commitment of a usage statement.
public struct KaigiProofOutputsV1: Equatable, Sendable {
  static let byteCount = 96
  public let commitment: KaigiAuthorizationScalarV1
  public let nullifier: KaigiAuthorizationScalarV1
  /// Pre-state digest: a participation digest for join and leave, the empty roster root for
  /// create, else the authorization root.
  public let preRosterRoot: KaigiHashV1

  public init(
    commitment: KaigiAuthorizationScalarV1, nullifier: KaigiAuthorizationScalarV1,
    preRosterRoot: KaigiHashV1
  ) {
    self.commitment = commitment
    self.nullifier = nullifier
    self.preRosterRoot = preRosterRoot
  }

  init(bytes: Data) throws {
    let bytes = Data(bytes)
    guard bytes.count == Self.byteCount else {
      throw KaigiProofErrorV1(code: .internalFailure, message: "the native bridge returned invalid outputs")
    }
    try self.init(
      commitment: KaigiAuthorizationScalarV1(bytes: bytes[0..<32]),
      nullifier: KaigiAuthorizationScalarV1(bytes: bytes[32..<64]),
      preRosterRoot: KaigiHashV1(bytes: bytes[64..<96]))
  }

  var bytes: Data { commitment.bytes + nullifier.bytes + preRosterRoot.bytes }
}

/// The public outputs of a statement and its canonical proof envelope.
public struct KaigiProofArtifactsV1: Equatable, Sendable {
  public let outputs: KaigiProofOutputsV1
  /// Canonical Norito `OpenVerifyEnvelope`.
  public let proof: Data

  public init(outputs: KaigiProofOutputsV1, proof: Data) {
    self.outputs = outputs
    self.proof = Data(proof)
  }

  func authorization() throws -> KaigiPrivacyArtifactsV1 {
    try KaigiPrivacyArtifactsV1(
      commitment: .init(commitment: outputs.commitment), nullifier: .init(digest: outputs.nullifier),
      rosterRoot: outputs.preRosterRoot, proof: proof)
  }

  func usage() throws -> KaigiUsagePrivacyV1 {
    try KaigiUsagePrivacyV1(commitment: outputs.nullifier, proof: proof)
  }
}

/// Derivation, proving and verification of private Kaigi statements in the native bridge.
/// Proving blocks, so call it away from the main thread.
public enum KaigiProofsV1 {
  /// Authorization and usage key hashes of this build.
  public static func verifyingKeyHashes() throws -> (authorization: Data, usage: Data) {
    let hashes = try KaigiProofNativeV1.shared().verifyingKeyHashes()
    return (Data(hashes.prefix(32)), Data(hashes.dropFirst(32)))
  }

  /// Derive the commitment, nullifier and pre-state digest without proving.
  public static func derive(_ statement: KaigiStatementV1, blinding: KaigiBlindingV1) throws -> KaigiProofOutputsV1 {
    let native = try KaigiProofNativeV1.shared()
    return try KaigiProofOutputsV1(
      bytes: blinding.storage.borrow { try native.derive(statement: statement.frame, blinding: $0) })
  }

  /// Prove a statement. The proof has passed local verification when this returns.
  public static func prove(_ statement: KaigiStatementV1, blinding: KaigiBlindingV1) throws -> KaigiProofArtifactsV1 {
    let native = try KaigiProofNativeV1.shared()
    let artifacts = try blinding.storage.borrow { try native.prove(statement: statement.frame, blinding: $0) }
    return KaigiProofArtifactsV1(
      outputs: try KaigiProofOutputsV1(bytes: artifacts.prefix(KaigiProofOutputsV1.byteCount)),
      proof: artifacts.dropFirst(KaigiProofOutputsV1.byteCount))
  }

  /// Verify artifacts under the key hash that the network's certified ZK policy pins.
  /// Throws unless the proof establishes exactly this statement.
  public static func verify(
    _ statement: KaigiStatementV1, artifacts: KaigiProofArtifactsV1, verifyingKeyHash: Data
  ) throws {
    try KaigiProofNativeV1.shared().verify(
      statement: statement.frame, artifacts: artifacts.outputs.bytes + artifacts.proof,
      verifyingKeyHash: verifyingKeyHash)
  }
}

/// One builder per private action. Each proves the action from certified call state, verifies the
/// proof locally and returns the finished instruction. Proving blocks, so call them away from the
/// main thread.
///
/// When the ledger rejects an instruction with a `KaigiStaleStateV1`, read the state again and
/// build a new one.
public enum KaigiPrivateCallsV1 {
  /// Create a private call hosted by `hostID`.
  public static func create(
    networkID: NetworkId,
    callID: KaigiIdV1,
    hostID: String,
    blinding: KaigiBlindingV1,
    title: String? = nil,
    description: String? = nil,
    maxParticipants: UInt32? = nil,
    gasRatePerMinute: UInt64 = 0,
    metadata: [String: ToriiJSONValue] = [:],
    scheduledStartMs: UInt64? = nil,
    roomPolicy: KaigiRoomPolicyV1 = .authenticated,
    relayManifest: KaigiRelayManifestV1? = nil
  ) throws -> CreateKaigiInstructionV1 {
    let call = try NewKaigiV1(
      id: callID, host: hostID, title: title, description: description,
      maxParticipants: maxParticipants, gasRatePerMinute: gasRatePerMinute, metadata: metadata,
      scheduledStartMs: scheduledStartMs, privacyMode: .zkRosterV1, roomPolicy: roomPolicy,
      relayManifest: relayManifest)
    let statement = try KaigiStatementV1.hostCreate(networkID: networkID, callID: callID, hostID: hostID)
    return try CreateKaigiInstructionV1(
      call: call,
      privacyArtifacts: KaigiProofsV1.prove(statement, blinding: blinding).authorization())
  }

  /// Join the call. `participant` is the signing account, by default the subject.
  public static func join(
    _ state: KaigiCallStateV1, blinding: KaigiBlindingV1, participant: String? = nil
  ) throws -> JoinKaigiInstructionV1 {
    let proven = try KaigiProofsV1.prove(.join(state), blinding: blinding)
    return try JoinKaigiInstructionV1(
      callID: state.callID, participant: participant ?? state.subjectID,
      privacyArtifacts: proven.authorization())
  }

  /// Leave the call with the opening that joined it. `participant` is the signing account, by
  /// default the subject. After a rekey it is the successor account.
  public static func leave(
    _ state: KaigiCallStateV1, blinding: KaigiBlindingV1, participant: String? = nil
  ) throws -> LeaveKaigiInstructionV1 {
    let proven = try KaigiProofsV1.prove(.leave(state), blinding: blinding)
    return try LeaveKaigiInstructionV1(
      callID: state.callID, participant: participant ?? state.subjectID,
      privacyArtifacts: proven.authorization())
  }

  /// End the call as its host, with the opening that created it.
  public static func end(
    _ state: KaigiCallStateV1, blinding: KaigiBlindingV1, endedAtMs: UInt64? = nil
  ) throws -> EndKaigiInstructionV1 {
    let proven = try KaigiProofsV1.prove(.hostEnd(state), blinding: blinding)
    return EndKaigiInstructionV1(
      callID: state.callID, endedAtMs: endedAtMs, privacyArtifacts: try proven.authorization())
  }

  /// Record the next usage segment as the host, with the opening that created the call.
  public static func recordUsage(
    _ state: KaigiCallStateV1, blinding: KaigiBlindingV1, durationMs: UInt64, billedGas: UInt64
  ) throws -> RecordKaigiUsageInstructionV1 {
    let proven = try KaigiProofsV1.prove(
      .usage(state, durationMs: durationMs, billedGas: billedGas), blinding: blinding)
    return try RecordKaigiUsageInstructionV1(
      callID: state.callID, durationMs: durationMs, billedGas: billedGas, privacy: proven.usage())
  }
}
