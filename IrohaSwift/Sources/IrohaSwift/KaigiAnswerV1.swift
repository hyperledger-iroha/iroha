import Foundation

/// Lifecycle of a call at committed ledger time.
public enum KaigiCallStatusV1: String, Decodable, Sendable {
  case active
  case expired
  case ended
}

/// Read one Torii answer about a call, reporting invalid bytes as an invalid statement. `label`
/// names the answer in refusals. The host's own `metadata` may hold fractions.
func readKaigiAnswerV1<Fields: Decodable, T>(
  _ answer: Data, _ label: String, as fields: Fields.Type, _ build: (Fields) throws -> T
) throws -> T {
  do {
    try StrictJSONDuplicateKeyRejector.rejectDuplicateObjectKeys(
      in: answer, integerValidationExcludedSubtrees: ["metadata"], requireAllNumbersInteger: true)
    return try build(JSONDecoder().decode(fields, from: answer))
  } catch let error as KaigiProofErrorV1 {
    throw error
  } catch {
    throw KaigiProofErrorV1.invalidStatement("invalid \(label): \(error)")
  }
}

func kaigiAnswerCallIDV1(_ value: String) throws -> KaigiIdV1 {
  let call = value.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
  guard call.count == 2 else {
    throw KaigiProofErrorV1.invalidStatement("the answer has an invalid call_id")
  }
  return try KaigiIdV1(domainID: String(call[0]), callName: String(call[1]))
}

/// Exactly 64 lower-case hexadecimal digits.
func kaigiAnswerHex32V1(_ value: String) throws -> Data {
  guard value.utf8.count == 64,
    value.utf8.allSatisfy({ (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }),
    let bytes = Data(hexString: value)
  else {
    throw KaigiProofErrorV1.invalidStatement("hashes and keys are 64 lower-case hex digits")
  }
  return bytes
}

extension KeyedDecodingContainer where Key == KaigiJSONKeyV1 {
  func value<T: Decodable>(_ name: String, as type: T.Type = T.self) throws -> T {
    try decode(type, forKey: KaigiJSONKeyV1(name))
  }

  /// A field that may be absent. A null one is refused.
  func optional<T: Decodable>(_ name: String, as type: T.Type = T.self) throws -> T? {
    contains(KaigiJSONKeyV1(name)) ? try value(name, as: type) : nil
  }

  /// The run of the call, which only a typed call has.
  func kaigiInstance() throws -> KaigiHashV1? {
    try optional("instance_hex", as: String.self).map {
      try KaigiHashV1(bytes: kaigiAnswerHex32V1($0))
    }
  }
}

/// Name the run of a typed call, and refuse a call without one.
func kaigiCallInstanceV1(
  networkID: NetworkId, callID: KaigiIdV1, instance: KaigiHashV1?
) throws -> KaigiCallInstanceV1 {
  guard let instance else {
    throw KaigiProofErrorV1.invalidStatement("the call is not a typed call")
  }
  return KaigiCallInstanceV1(networkID: networkID, callID: callID, instance: instance)
}
