import Foundation

private let sessionSchemaV1 = "iroha_data_model::kaigi::session::"

private func sessionStructV1(_ fields: [Data]) -> Data {
  var writer = CompactNoritoWriter()
  for field in fields { writer.writeField(field) }
  return writer.data
}

/// One run of a typed call. A later call under the same name has another instance, so a deposit or
/// voucher for one run is worth nothing in the next.
public struct KaigiCallInstanceV1: Equatable, Sendable {
  public let networkID: NetworkId
  public let callID: KaigiIdV1
  /// Hash that the ledger gave this run when it was created.
  public let instance: KaigiHashV1

  public init(networkID: NetworkId, callID: KaigiIdV1, instance: KaigiHashV1) {
    self.networkID = networkID
    self.callID = callID
    self.instance = instance
  }
}

/// Identity of a member's media key: the hash of the complete public key.
///
/// The media key signs media handshakes off the ledger. Name a fresh key for each call; it is not
/// an account key and can use any signature algorithm.
public struct KaigiMediaKeyIdV1: Equatable, Hashable, Sendable {
  private let hash: KaigiHashV1

  public init(bytes: Data) throws { hash = try KaigiHashV1(bytes: bytes) }

  /// Identify a public key given as its canonical multihash.
  public static func of(publicKey: String) throws -> Self {
    try Self(bytes: KaigiProofNativeV1.shared().mediaKeyID(publicKey: Data(publicKey.utf8)))
  }

  /// Exact 32 bytes of the hash.
  public var bytes: Data { hash.bytes }
}

/// What the host charges for a call. Members agree to it one by one, when a deposit repeats it.
///
/// `assetDefinitionID` is the canonical Base58 literal and `pricePerMinute` a canonical decimal.
/// `claimWindowMs` is the time the host has to claim after a member leaves or the call closes.
public struct KaigiTariffV1: Equatable, Sendable {
  /// Accepted claim windows, 10 minutes to 24 hours.
  public static let claimWindowsMs: ClosedRange<UInt64> = 600_000...86_400_000

  public let assetDefinitionID: String
  public let pricePerMinute: String
  public let claimWindowMs: UInt64
  let payload: Data

  public init(assetDefinitionID: String, pricePerMinute: String, claimWindowMs: UInt64) throws {
    payload = try sessionStructV1([
      CanonicalNorito.encodeCompactAssetDefinitionId(assetDefinitionID),
      CanonicalNorito.encodeCompactQuantity(pricePerMinute),
      CompactNorito.encodeUInt64(claimWindowMs),
    ])
    guard pricePerMinute != "0" else {
      throw KaigiProofErrorV1.invalidStatement("the price per minute must be positive")
    }
    guard Self.claimWindowsMs.contains(claimWindowMs) else {
      throw KaigiProofErrorV1.invalidStatement(
        "the claim window must be \(Self.claimWindowsMs.lowerBound) to \(Self.claimWindowsMs.upperBound) ms")
    }
    self.assetDefinitionID = assetDefinitionID
    self.pricePerMinute = pricePerMinute
    self.claimWindowMs = claimWindowMs
  }

  /// Whether a canonical quantity pays for at least one minute.
  func coversOneMinute(_ quantity: String) -> Bool {
    func parts(_ value: String) -> (Int, String, String) {
      let digits = value.split(separator: ".")
      return (digits[0].count, String(digits[0]), digits.count == 2 ? String(digits[1]) : "")
    }
    return parts(quantity) >= parts(pricePerMinute)
  }
}

/// The Ed25519 key that signs one deposit's vouchers, held in a buffer that `close` clears. It is
/// not an account key.
///
/// Use a new key for each deposit, and keep its exported bytes under owner-only custody until the
/// deposit is closed.
public final class KaigiVoucherKeyV1: Sendable, CustomStringConvertible {
  /// Exact width of the seed.
  public static let byteCount = KaigiSecretStorageV1.byteCount
  let storage: KaigiSecretStorageV1
  /// The public key that the deposit names.
  public let publicKey: Data

  public convenience init(bytes: Data) throws {
    try self.init(KaigiSecretStorageV1(bytes: bytes, label: "voucher key"))
  }

  private init(_ storage: KaigiSecretStorageV1) throws {
    self.storage = storage
    let native = try KaigiProofNativeV1.shared()
    publicKey = try storage.borrow { try native.voucherPublicKey(seed: $0) }
  }

  /// Create a new key from the operating system's random source.
  public static func generate() throws -> KaigiVoucherKeyV1 {
    try KaigiVoucherKeyV1(
      KaigiSecretStorageV1(label: "voucher key") { buffer in
        var random = SystemRandomNumberGenerator()
        for index in buffer.indices { buffer[index] = random.next() }
      })
  }

  /// Acknowledge service. The host keeps only the newest voucher.
  public func sign(_ body: KaigiUsageVoucherBodyV1) throws -> KaigiUsageVoucherV1 {
    let native = try KaigiProofNativeV1.shared()
    return try KaigiUsageVoucherV1(
      frame: storage.borrow { try native.signVoucher(body: body.frame, seed: $0) })
  }

  /// Return a copy for private storage. The caller clears it after use.
  public func exportCopy() throws -> Data { try storage.borrow { Data($0) } }

  /// Clear the key. Later use fails.
  public func close() { storage.close() }

  public var description: String { "KaigiVoucherKeyV1([REDACTED])" }
}

/// What a member acknowledges to the host.
///
/// `payer` is the member's original account, `serial` the deposit the voucher draws on, and
/// `cumulativeMs` all service received since that deposit.
public struct KaigiUsageVoucherBodyV1: Equatable, Sendable {
  public let networkID: NetworkId
  /// Run of the call that was served.
  public let instance: KaigiHashV1
  public let payer: String
  public let serial: UInt64
  public let cumulativeMs: UInt64
  let payload: Data

  /// Acknowledge service in one call.
  public init(call: KaigiCallInstanceV1, payer: String, serial: UInt64, cumulativeMs: UInt64) throws {
    try self.init(
      networkID: call.networkID, instance: call.instance, payer: payer, serial: serial,
      cumulativeMs: cumulativeMs)
  }

  init(
    networkID: NetworkId, instance: KaigiHashV1, payer: String, serial: UInt64, cumulativeMs: UInt64
  ) throws {
    guard cumulativeMs > 0 else {
      throw KaigiProofErrorV1.invalidStatement("a voucher must acknowledge some service")
    }
    self.networkID = networkID
    self.instance = instance
    self.payer = try kaigiCanonicalAccountID(payer, field: "payer")
    self.serial = serial
    self.cumulativeMs = cumulativeMs
    payload = try sessionStructV1([
      networkID.bytes, instance.bytes, CanonicalNorito.encodeCompactAccountId(self.payer),
      CompactNorito.encodeUInt64(serial), CompactNorito.encodeUInt64(cumulativeMs),
    ])
  }

  /// Canonical Norito frame.
  public var frame: Data {
    noritoEncode(
      typeName: sessionSchemaV1 + "KaigiUsageVoucherBodyV1", payload: payload,
      flags: NoritoHeader.compactLen)
  }

  /// Digest that the voucher key signs.
  public func signingDigest() throws -> Data {
    try KaigiProofNativeV1.shared().voucherDigest(body: frame)
  }

  public static func == (left: Self, right: Self) -> Bool { left.payload == right.payload }
}

/// A member's signed acknowledgement of service received. The member sends it to the host off the
/// ledger.
public struct KaigiUsageVoucherV1: Equatable, Sendable {
  private static let maximumFrameBytes = 1_024
  private static let signatureByteCount = 64

  public let body: KaigiUsageVoucherBodyV1
  /// Ed25519 signature over the body's signing digest.
  public let signature: Data

  /// Read one canonical voucher frame. This does not check the signature. Any other bytes are an
  /// invalid statement.
  public init(frame: Data) throws {
    do {
      guard frame.count <= Self.maximumFrameBytes, let decoded = noritoDecodeFrame(Data(frame)) else {
        throw KaigiProofErrorV1.invalidStatement("invalid Kaigi usage voucher frame")
      }
      var voucher = CanonicalNoritoReader(data: decoded.payload)
      var fields = CanonicalNoritoReader(data: try voucher.readCompactField())
      let signed = try voucher.readCompactField()
      let networkID = try NetworkId(bytes: fields.readCompactField())
      let instance = try KaigiHashV1(bytes: fields.readCompactField())
      let payer = try AccountIdCodec.decode(fields.readCompactField())
      var serial = CanonicalNoritoReader(data: try fields.readCompactField())
      var cumulative = CanonicalNoritoReader(data: try fields.readCompactField())
      body = try KaigiUsageVoucherBodyV1(
        networkID: networkID, instance: instance, payer: payer.displayFormats().i105,
        serial: serial.readUInt64LE(), cumulativeMs: cumulative.readUInt64LE())
      // A fixed byte array in a derived record is raw bytes, without a prefix per byte.
      signature = signed
    } catch let error as KaigiProofErrorV1 {
      throw error
    } catch {
      throw KaigiProofErrorV1.invalidStatement("invalid Kaigi usage voucher frame: \(error)")
    }
    // One encoding per voucher: trailing, padded and re-framed bytes differ here.
    guard signature.count == Self.signatureByteCount, self.frame == frame else {
      throw KaigiProofErrorV1.invalidStatement("Kaigi usage voucher frame is not canonical")
    }
  }

  var payload: Data { sessionStructV1([body.payload, signature]) }

  /// Canonical Norito frame.
  public var frame: Data {
    noritoEncode(
      typeName: sessionSchemaV1 + "KaigiUsageVoucherV1", payload: payload,
      flags: NoritoHeader.compactLen)
  }

  /// Check the signature under the public voucher key that the deposit names. Throws unless that
  /// key signed exactly this voucher.
  public func verify(voucherPublicKey: Data) throws {
    try KaigiProofNativeV1.shared().verifyVoucher(frame, voucherPublicKey: voucherPublicKey)
  }
}

/// A finished instruction that only typed calls have.
public struct KaigiSessionInstructionV1: KaigiInstructionV1, Equatable {
  public let wireID: String
  public let concreteSchemaName: String
  private let payload: Data

  init(_ type: String, wire: String, callID: KaigiIdV1, _ fields: Data...) {
    wireID = "iroha.kaigi.\(wire).v1"
    concreteSchemaName = "iroha_data_model::isi::kaigi_session::\(type)"
    payload = sessionStructV1([KaigiInstructionNoritoV1.kaigiID(callID)] + fields)
  }

  public func barePayload() throws -> Data { payload }
}

/// One builder per action that only typed calls have: media keys, payment for acknowledged
/// service, and removal of closed calls. They need the `iroha.kaigi.sessions.v1` addition.
///
/// Creating, joining, leaving and ending a call keep their own instructions. These builders make
/// ledger instructions only; they do not carry media or establish media keys between peers.
public enum KaigiSessionCallsV1 {
  /// Vouch for the signer's media key in one call. Every change starts a new roster epoch.
  public static func setMediaKey(
    callID: KaigiIdV1, mediaKey: KaigiMediaKeyIdV1
  ) -> KaigiSessionInstructionV1 {
    changeMediaKey(callID, mediaKey)
  }

  /// Withdraw the signer's media key, which ends the signer's part in media.
  public static func withdrawMediaKey(callID: KaigiIdV1) -> KaigiSessionInstructionV1 {
    changeMediaKey(callID, nil)
  }

  /// Set the price of the call. Only the host can, and only once.
  public static func setTariff(callID: KaigiIdV1, tariff: KaigiTariffV1) -> KaigiSessionInstructionV1 {
    KaigiSessionInstructionV1("SetKaigiTariffV1", wire: "tariff.set", callID: callID, tariff.payload)
  }

  /// Open a deposit of `amount` that pays for service in one call. The host can take at most this
  /// amount, only at `tariff`, and only for service that `voucherKey` acknowledges.
  ///
  /// The ledger refuses a deposit whose instance or tariff differs from the stored one, and one
  /// that does not cover a minute.
  public static func fundUsage(
    _ call: KaigiCallInstanceV1, tariff: KaigiTariffV1, voucherKey: KaigiVoucherKeyV1, amount: String
  ) throws -> KaigiSessionInstructionV1 {
    let quantity = try CanonicalNorito.encodeCompactQuantity(amount)
    guard tariff.coversOneMinute(amount) else {
      throw KaigiProofErrorV1.invalidStatement("a first deposit must cover at least one minute")
    }
    return fund(call, tariff, voucherKey, quantity)
  }

  /// Add any positive `amount` to the open deposit that names the same `voucherKey`.
  public static func topUpUsage(
    _ call: KaigiCallInstanceV1, tariff: KaigiTariffV1, voucherKey: KaigiVoucherKeyV1, amount: String
  ) throws -> KaigiSessionInstructionV1 {
    let quantity = try CanonicalNorito.encodeCompactQuantity(amount)
    guard amount != "0" else {
      throw KaigiProofErrorV1.invalidStatement("the amount must be positive")
    }
    return fund(call, tariff, voucherKey, quantity)
  }

  /// Claim payment with a member's newest voucher. The voucher must belong to this call and verify
  /// under the public voucher key of the member's certified deposit.
  public static func claimUsage(
    _ call: KaigiCallInstanceV1, voucher: KaigiUsageVoucherV1, voucherPublicKey: Data
  ) throws -> KaigiSessionInstructionV1 {
    guard voucher.body.networkID == call.networkID, voucher.body.instance == call.instance else {
      throw KaigiProofErrorV1.invalidStatement(
        "the voucher belongs to another network or call instance")
    }
    try voucher.verify(voucherPublicKey: voucherPublicKey)
    return KaigiSessionInstructionV1(
      "ClaimKaigiUsageV1", wire: "usage.claim", callID: call.callID, voucher.payload)
  }

  /// Return the rest of a deposit to `payer`, the member's original account, and close it. The
  /// host can at any time; anyone can once the claim window has passed.
  public static func refundUsage(callID: KaigiIdV1, payer: String) throws -> KaigiSessionInstructionV1 {
    KaigiSessionInstructionV1(
      "RefundKaigiUsageV1", wire: "usage.refund", callID: callID,
      try CanonicalNorito.encodeCompactAccountId(kaigiCanonicalAccountID(payer, field: "payer")))
  }

  /// Remove a bounded part of a closed call. The ledger refuses this until seven days after the
  /// call closed. Repeat until the call is gone.
  public static func prune(callID: KaigiIdV1) -> KaigiSessionInstructionV1 {
    KaigiSessionInstructionV1("PruneKaigiV1", wire: "prune", callID: callID)
  }

  private static func changeMediaKey(
    _ callID: KaigiIdV1, _ mediaKey: KaigiMediaKeyIdV1?
  ) -> KaigiSessionInstructionV1 {
    KaigiSessionInstructionV1(
      "SetKaigiMediaKeyV1", wire: "media_key.set", callID: callID,
      KaigiInstructionNoritoV1.optional(mediaKey) { $0.bytes })
  }

  private static func fund(
    _ call: KaigiCallInstanceV1, _ tariff: KaigiTariffV1, _ voucherKey: KaigiVoucherKeyV1,
    _ quantity: Data
  ) -> KaigiSessionInstructionV1 {
    KaigiSessionInstructionV1(
      "FundKaigiUsageV1", wire: "usage.fund", callID: call.callID, call.instance.bytes,
      tariff.payload, voucherKey.publicKey, quantity)
  }
}
