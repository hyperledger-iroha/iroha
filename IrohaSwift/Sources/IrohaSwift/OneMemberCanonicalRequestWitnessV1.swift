import Foundation

public enum OneMemberCanonicalRequestErrorV1: Error, Equatable {
    case bridgeUnavailable, invalidInput, signerMismatch, invalidNativeOutput
    case nativeRejected(Int32)
}

/// Native owns the actual CanonicalRequestWitnessV1 codec and signing frame.
/// This adapter holds immutable owned buffers across the app-owned signature
/// callback. No private signing key crosses FFI and no alternate codec exists.
enum OneMemberCanonicalRequestWitnessV1 {
    static let maximumSubjectBytes = 36 * 1024
    static let maximumMessageBytes = 4 * 64 * 1024 + 1024
    static let maximumOutputBytes = 4096
    static func owned(_ input: Data) -> Data {
        input.withUnsafeBytes { buffer in
            guard let pointer = buffer.baseAddress, !buffer.isEmpty else { return Data() }
            return Data(bytes: pointer, count: buffer.count)
        }
    }
    private struct Inputs {
        let subject: Data
        let message: Data
        let timestamp: UInt64
        let nonce: Data
    }
    #if canImport(Darwin)
    private typealias Prepare = @convention(c) (
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UInt64, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, UnsafeMutablePointer<CUnsignedLong>?
    ) -> Int32
    private typealias Finalize = @convention(c) (
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, UnsafeMutablePointer<CUnsignedLong>?
    ) -> Int32
    private typealias Free = @convention(c) (UnsafeMutableRawPointer?) -> Void
    #endif

    static func encode(subject: Data, canonicalNetworkMessage: Data, timestampMs: UInt64,
                       nonce: String, sign: (Data) throws -> Data) throws -> Data {
        let domain = Data("iroha.app.request.network.v1\0".utf8)
        let nonceBytes = Data(nonce.utf8)
        guard !subject.isEmpty, subject.count <= maximumSubjectBytes,
              canonicalNetworkMessage.count >= domain.count + 32 + 69,
              canonicalNetworkMessage.count <= maximumMessageBytes,
              canonicalNetworkMessage.starts(with: domain),
              !nonceBytes.isEmpty, nonceBytes.count <= 256,
              nonceBytes.allSatisfy({ (0x21...0x7e).contains($0) }) else { throw OneMemberCanonicalRequestErrorV1.invalidInput }
        let input = Inputs(subject: owned(subject), message: owned(canonicalNetworkMessage),
                           timestamp: timestampMs, nonce: owned(nonceBytes))
        #if canImport(Darwin)
        let bridge = NoritoNativeBridge.shared
        guard bridge.isAvailable,
              let prepare: Prepare = bridge.resolveNativeSymbol("connect_norito_canonical_request_witness_prepare_v1", as: Prepare.self),
              let finalize: Finalize = bridge.resolveNativeSymbol("connect_norito_canonical_request_witness_finalize_v1", as: Finalize.self),
              let free: Free = bridge.resolveNativeSymbol("connect_norito_free", as: Free.self) else { throw OneMemberCanonicalRequestErrorV1.bridgeUnavailable }
        func pointers<R>(_ operation: (UnsafePointer<UInt8>?, UnsafePointer<UInt8>?, UnsafePointer<UInt8>?) throws -> R) rethrows -> R {
            try input.subject.withUnsafeBytes { subject in
                try input.message.withUnsafeBytes { message in
                    try input.nonce.withUnsafeBytes { nonce in
                        try operation(subject.bindMemory(to: UInt8.self).baseAddress,
                                      message.bindMemory(to: UInt8.self).baseAddress,
                                      nonce.bindMemory(to: UInt8.self).baseAddress)
                    }
                }
            }
        }
        func output(_ operation: (UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>, UnsafeMutablePointer<CUnsignedLong>) -> Int32) throws -> Data {
            var pointer: UnsafeMutablePointer<UInt8>?
            var count: CUnsignedLong = 0
            let status = operation(&pointer, &count)
            defer { if let pointer { free(UnsafeMutableRawPointer(pointer)) } }
            guard status == 0 else { throw OneMemberCanonicalRequestErrorV1.nativeRejected(status) }
            guard let pointer, count > 0, count <= CUnsignedLong(maximumOutputBytes) else { throw OneMemberCanonicalRequestErrorV1.invalidNativeOutput }
            return Data(bytes: pointer, count: Int(count))
        }
        func frame() throws -> Data {
            try pointers { subject, message, nonce in
                try output { pointer, count in
                    prepare(subject, CUnsignedLong(input.subject.count), message, CUnsignedLong(input.message.count),
                            input.timestamp, nonce, CUnsignedLong(input.nonce.count), pointer, count)
                }
            }
        }
        let plannedFrame = try frame()
        let signature = owned(try sign(owned(plannedFrame)))
        guard signature.count == 64 else { throw OneMemberCanonicalRequestErrorV1.invalidInput }
        // A callback cannot replace the original plan or any of its input bytes.
        guard try frame() == plannedFrame else { throw OneMemberCanonicalRequestErrorV1.invalidNativeOutput }
        return try pointers { subject, message, nonce in
            try signature.withUnsafeBytes { signature in
                try output { pointer, count in
                    finalize(subject, CUnsignedLong(input.subject.count), message, CUnsignedLong(input.message.count),
                             input.timestamp, nonce, CUnsignedLong(input.nonce.count),
                             signature.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(signature.count), pointer, count)
                }
            }
        }
        #else
        throw OneMemberCanonicalRequestErrorV1.bridgeUnavailable
        #endif
    }
}
