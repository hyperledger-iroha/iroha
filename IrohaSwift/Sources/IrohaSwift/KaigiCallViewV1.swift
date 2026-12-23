import Foundation

/// One call as the ledger shows it to everyone. `ToriiClient.getKaigiCall` returns it.
public struct KaigiCallViewV1: Equatable, Sendable {
  private let networkID: NetworkId
  private let instance: KaigiHashV1?
  /// Call that this view describes.
  public let callID: KaigiIdV1
  public let status: KaigiCallStatusV1
  /// What a member agrees to pay in a typed call, once the host has set it. Show it to the person
  /// before `KaigiSessionCallsV1.fundUsage`.
  public let tariff: KaigiTariffV1?

  /// Accept only the view of `callID`.
  init(networkID: NetworkId, callID: KaigiIdV1, response: Data) throws {
    self = try readKaigiAnswerV1(response, "call", as: ViewJSON.self) { fields in
      guard try kaigiAnswerCallIDV1(fields.callID) == callID else {
        throw KaigiProofErrorV1.invalidStatement("the answer describes another call")
      }
      return Self(networkID: networkID, callID: callID, fields: fields)
    }
  }

  private init(networkID: NetworkId, callID: KaigiIdV1, fields: ViewJSON) {
    self.networkID = networkID
    self.callID = callID
    instance = fields.instance
    status = fields.status
    tariff = fields.tariff
  }

  /// The run of a typed call that deposits, vouchers and claims name.
  public func callInstance() throws -> KaigiCallInstanceV1 {
    try kaigiCallInstanceV1(networkID: networkID, callID: callID, instance: instance)
  }

  private struct ViewJSON: Decodable {
    let callID: String
    let status: KaigiCallStatusV1
    let instance: KaigiHashV1?
    let tariff: KaigiTariffV1?

    init(from decoder: Decoder) throws {
      let fields = try decoder.container(keyedBy: KaigiJSONKeyV1.self)
      callID = try fields.value("call_id")
      status = try fields.value("status")
      instance = try fields.kaigiInstance()
      tariff = try fields.optional("tariff", as: TariffJSON.self)?.tariff
    }
  }

  private struct TariffJSON: Decodable {
    let tariff: KaigiTariffV1

    init(from decoder: Decoder) throws {
      let fields = try kaigiJSONFieldsV1(decoder, ["asset", "price_per_minute", "claim_window_ms"])
      tariff = try KaigiTariffV1(
        assetDefinitionID: fields.value("asset"), pricePerMinute: fields.value("price_per_minute"),
        claimWindowMs: fields.value("claim_window_ms"))
    }
  }
}
