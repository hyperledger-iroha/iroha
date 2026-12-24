import Foundation

/// A member's open deposit in a typed call. Vouchers for it name its `serial`.
public struct KaigiDepositV1: Equatable, Sendable {
  public let serial: UInt64
  /// Public half of the key that signs this deposit's vouchers.
  public let voucherPublicKey: Data
  /// Canonical decimal that the member paid in.
  public let funded: String
  /// Canonical decimal that the host was paid out.
  public let paid: String
  /// Service that the host was paid for.
  public let claimedMs: UInt64
  /// Time in the call before the current presence.
  public let meteredMs: UInt64
  /// Set while the member is in the call.
  public let presentSinceMs: UInt64?
  /// Set once the member has left.
  public let departedAtMs: UInt64?
}

/// The `deposit` object of a Torii participation answer.
struct KaigiDepositJSONV1: Decodable {
  let deposit: KaigiDepositV1

  init(from decoder: Decoder) throws {
    let fields = try kaigiJSONFieldsV1(
      decoder,
      [
        "serial", "voucher_key", "funded", "paid", "claimed_ms", "metered_ms", "present_since_ms",
        "departed_at_ms",
      ])
    func quantity(_ name: String) throws -> String {
      let value: String = try fields.value(name)
      _ = try CanonicalNorito.encodeCompactQuantity(value)
      return value
    }
    deposit = try KaigiDepositV1(
      serial: fields.value("serial"),
      voucherPublicKey: kaigiAnswerHex32V1(fields.value("voucher_key")),
      funded: quantity("funded"),
      paid: quantity("paid"),
      claimedMs: fields.value("claimed_ms"),
      meteredMs: fields.value("metered_ms"),
      presentSinceMs: fields.decodeIfPresent(UInt64.self, forKey: .init("present_since_ms")),
      departedAtMs: fields.decodeIfPresent(UInt64.self, forKey: .init("departed_at_ms")))
  }
}
