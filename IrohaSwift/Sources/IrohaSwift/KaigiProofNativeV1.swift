import Foundation

/// Kaigi entry points of the SDK's authenticated native bridge. The function pointers
/// are immutable and the native functions keep no state.
final class KaigiProofNativeV1: @unchecked Sendable {
  private typealias Input = UnsafePointer<UInt8>
  private typealias Buffer = UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>
  private typealias Length = UnsafeMutablePointer<Int>
  private typealias Revision = @convention(c) () -> UInt32
  private typealias Generate = @convention(c) (UnsafeMutablePointer<UInt8>, Int) -> Int32
  private typealias KeyHashes = @convention(c) (Buffer, Length) -> Int32
  private typealias Read = @convention(c) (Input, Int, Buffer, Length) -> Int32
  private typealias Open = @convention(c) (Input, Int, Input, Int, Buffer, Length) -> Int32
  private typealias Verify = @convention(c) (Input, Int, Input, Int, Input, Int, Buffer, Length) -> Int32
  private typealias Free = @convention(c) (UnsafeMutablePointer<UInt8>?) -> Void

  private static let requiredRevision: UInt32 = 1
  private static let maximumResultBytes = 128 * 1024
  private static let loaded = Result { try KaigiProofNativeV1() }

  private let generateFn: Generate
  private let keyHashesFn: KeyHashes
  private let deriveFn: Open
  private let proveFn: Open
  private let verifyFn: Verify
  private let mediaKeyIDFn: Read
  private let voucherKeyFn: Read
  private let voucherDigestFn: Read
  private let voucherSignFn: Open
  private let voucherVerifyFn: Open
  private let freeFn: Free

  static func shared() throws -> KaigiProofNativeV1 { try loaded.get() }

  private init() throws {
    let bridge = NoritoNativeBridge.shared
    let unavailable = KaigiProofErrorV1(
      code: .unavailable, message: "the loaded native bridge does not support Kaigi V1 calls")
    guard bridge.isAvailable else { throw unavailable }
    func symbol<T>(_ name: String, as type: T.Type) throws -> T {
      guard let function = bridge.resolveNativeSymbol(name, as: type) else { throw unavailable }
      return function
    }
    let revision = try symbol("connect_norito_kaigi_proof_revision_v1", as: Revision.self)
    guard revision() == Self.requiredRevision else { throw unavailable }
    generateFn = try symbol("connect_norito_kaigi_blinding_generate_v1", as: Generate.self)
    keyHashesFn = try symbol("connect_norito_kaigi_verifying_key_hashes_v1", as: KeyHashes.self)
    deriveFn = try symbol("connect_norito_kaigi_derive_v1", as: Open.self)
    proveFn = try symbol("connect_norito_kaigi_prove_v1", as: Open.self)
    verifyFn = try symbol("connect_norito_kaigi_verify_v1", as: Verify.self)
    mediaKeyIDFn = try symbol("connect_norito_kaigi_media_key_id_v1", as: Read.self)
    voucherKeyFn = try symbol("connect_norito_kaigi_voucher_key_v1", as: Read.self)
    voucherDigestFn = try symbol("connect_norito_kaigi_voucher_digest_v1", as: Read.self)
    voucherSignFn = try symbol("connect_norito_kaigi_voucher_sign_v1", as: Open.self)
    voucherVerifyFn = try symbol("connect_norito_kaigi_voucher_verify_v1", as: Open.self)
    freeFn = try symbol("connect_norito_free", as: Free.self)
  }

  func generateBlinding(into buffer: UnsafeMutableRawBufferPointer) throws {
    let status = generateFn(buffer.baseAddress!.assumingMemoryBound(to: UInt8.self), buffer.count)
    guard status == 0 else {
      throw KaigiProofErrorV1(
        code: Self.code(status), message: "the native bridge could not sample a blinding")
    }
  }

  func verifyingKeyHashes() throws -> Data { try output { keyHashesFn($0, $1) } }

  func derive(statement: Data, blinding: UnsafeRawBufferPointer) throws -> Data {
    try open(deriveFn, statement, blinding)
  }

  func prove(statement: Data, blinding: UnsafeRawBufferPointer) throws -> Data {
    try open(proveFn, statement, blinding)
  }

  func verify(statement: Data, artifacts: Data, verifyingKeyHash: Data) throws {
    _ = try borrow(statement) { statementPointer, statementCount in
      try borrow(artifacts) { artifactsPointer, artifactsCount in
        try borrow(verifyingKeyHash) { hashPointer, hashCount in
          try output {
            verifyFn(
              statementPointer, statementCount, artifactsPointer, artifactsCount,
              hashPointer, hashCount, $0, $1)
          }
        }
      }
    }
  }

  func mediaKeyID(publicKey: Data) throws -> Data {
    try borrow(publicKey) { pointer, count in try output { mediaKeyIDFn(pointer, count, $0, $1) } }
  }

  func voucherPublicKey(seed: UnsafeRawBufferPointer) throws -> Data {
    let secret = seed.baseAddress!.assumingMemoryBound(to: UInt8.self)
    return try output { voucherKeyFn(secret, seed.count, $0, $1) }
  }

  func voucherDigest(body: Data) throws -> Data {
    try borrow(body) { pointer, count in try output { voucherDigestFn(pointer, count, $0, $1) } }
  }

  func signVoucher(body: Data, seed: UnsafeRawBufferPointer) throws -> Data {
    try open(voucherSignFn, body, seed)
  }

  func verifyVoucher(_ voucher: Data, voucherPublicKey: Data) throws {
    _ = try borrow(voucher) { pointer, count in
      try borrow(voucherPublicKey) { key, keyCount in
        try output { voucherVerifyFn(pointer, count, key, keyCount, $0, $1) }
      }
    }
  }

  private func open(_ function: Open, _ input: Data, _ secret: UnsafeRawBufferPointer) throws -> Data {
    let bytes = secret.baseAddress!.assumingMemoryBound(to: UInt8.self)
    return try borrow(input) { pointer, count in
      try output { function(pointer, count, bytes, secret.count, $0, $1) }
    }
  }

  /// A nonzero status is a stable refusal code whose text is in the output buffer.
  private func output(_ call: (Buffer, Length) -> Int32) throws -> Data {
    var pointer: UnsafeMutablePointer<UInt8>?
    var count = 0
    let status = call(&pointer, &count)
    defer { freeFn(pointer) }
    guard (0...Self.maximumResultBytes).contains(count), pointer != nil || count == 0 else {
      throw KaigiProofErrorV1(code: .internalFailure, message: "the native bridge returned an invalid buffer")
    }
    let bytes = pointer.map { Data(bytes: $0, count: count) } ?? Data()
    guard status == 0 else {
      throw KaigiProofErrorV1(code: Self.code(status), message: String(decoding: bytes, as: UTF8.self))
    }
    return bytes
  }

  /// Native code refuses an empty input itself; an empty `Data` has no base address to pass.
  private func borrow<T>(_ data: Data, _ action: (Input, Int) throws -> T) throws -> T {
    try data.withUnsafeBytes { raw in
      guard let pointer = raw.bindMemory(to: UInt8.self).baseAddress else {
        throw KaigiProofErrorV1(code: .invalidInput, message: "native Kaigi input is empty")
      }
      return try action(pointer, raw.count)
    }
  }

  private static func code(_ status: Int32) -> KaigiProofErrorCodeV1 {
    KaigiProofErrorCodeV1(rawValue: status) ?? .internalFailure
  }
}
