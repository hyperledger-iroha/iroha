import Foundation

/// An exact verified V2 page and its successor checkpoint returned together by native verification.
/// Persist both before requesting the next page. A progress page may contain a null projection;
/// only a terminal page with a nonnull projection can support fresh policy admission.
public struct ValidationFeeVerifiedNativePageV2: Sendable {
    public let pageJSON: Data
    public let promotedCheckpoint: Data
    fileprivate init(pageJSON: Data, promotedCheckpoint: Data) {
        self.pageJSON = pageJSON
        self.promotedCheckpoint = promotedCheckpoint
    }
}

public enum ValidationFeeFinalityErrorV2: Error, Equatable, Sendable {
    case invalidInput
    case bridgeUnavailable
    case nativeRejected(Int32)
    case invalidNativeOutput
}

/// Bounded access to the current native fee-policy proof API. Swift does not parse proofs.
public enum ValidationFeeFinalityV2 {
    public static let maximumProofBytes = 4 * 1024 * 1024
    public static let maximumCheckpointBytes = 68 * 1024 * 1024
    /// Independent native JSON output limit; the proof's encoded size does not bound its expansion.
    public static let maximumPageJSONBytes = 4 * 1024 * 1024

    /// Framing validation only. This helper cannot construct an authenticated page.
    static func validatePageJSONBytes(_ bytes: Data) throws {
        guard !bytes.isEmpty, bytes.count <= maximumPageJSONBytes,
              String(data: bytes, encoding: .utf8) != nil else {
            throw ValidationFeeFinalityErrorV2.invalidNativeOutput
        }
    }

    private typealias RequestFn = @convention(c) (UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, UnsafeMutablePointer<CUnsignedLong>?) -> Int32
    private typealias VerifyFn = @convention(c) (
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, UnsafeMutablePointer<CUnsignedLong>?,
        UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, UnsafeMutablePointer<CUnsignedLong>?) -> Int32
    private typealias FreeFn = @convention(c) (UnsafeMutablePointer<UInt8>?) -> Void

    /// Encode the canonical request from the complete retained checkpoint.
    public static func request(checkpoint: Data) throws -> Data {
        guard !checkpoint.isEmpty, checkpoint.count <= maximumCheckpointBytes else {
            throw ValidationFeeFinalityErrorV2.invalidInput
        }
        #if canImport(Darwin)
        let bridge = NoritoNativeBridge.shared
        guard bridge.isAvailable,
              let invoke = bridge.resolveNativeSymbol("connect_norito_validation_fee_current_policy_proof_request_v2", as: RequestFn.self),
              let free = bridge.resolveNativeSymbol("connect_norito_free", as: FreeFn.self) else {
            throw ValidationFeeFinalityErrorV2.bridgeUnavailable
        }
        var output: UnsafeMutablePointer<UInt8>?
        var length: CUnsignedLong = 0
        defer { if let output { free(output) } }
        let status = checkpoint.withUnsafeBytes { bytes in
            invoke(bytes.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(bytes.count), &output, &length)
        }
        guard status == 0 else { throw ValidationFeeFinalityErrorV2.nativeRejected(status) }
        guard let output, length > 0, length <= 1024 else {
            throw ValidationFeeFinalityErrorV2.invalidNativeOutput
        }
        return Data(bytes: output, count: Int(length))
        #else
        throw ValidationFeeFinalityErrorV2.bridgeUnavailable
        #endif
    }

    /// Verify the original proof against immutable network/genesis pins and the full checkpoint.
    public static func verify(proof: Data, networkID: Data, policyChainGenesisHash: Data,
                              checkpoint: Data) throws -> ValidationFeeVerifiedNativePageV2 {
        guard !proof.isEmpty, proof.count <= maximumProofBytes,
              networkID.count == 32, policyChainGenesisHash.count == 32,
              !checkpoint.isEmpty, checkpoint.count <= maximumCheckpointBytes else {
            throw ValidationFeeFinalityErrorV2.invalidInput
        }
        #if canImport(Darwin)
        let bridge = NoritoNativeBridge.shared
        guard bridge.isAvailable,
              let invoke = bridge.resolveNativeSymbol("connect_norito_validation_fee_current_policy_proof_verify_v2", as: VerifyFn.self),
              let free = bridge.resolveNativeSymbol("connect_norito_free", as: FreeFn.self) else {
            throw ValidationFeeFinalityErrorV2.bridgeUnavailable
        }
        var page: UnsafeMutablePointer<UInt8>?, promoted: UnsafeMutablePointer<UInt8>?
        var pageLength: CUnsignedLong = 0, promotedLength: CUnsignedLong = 0
        defer {
            if let page { free(page) }
            if let promoted, promoted != page { free(promoted) }
        }
        let status = proof.withUnsafeBytes { proofBytes in networkID.withUnsafeBytes { networkBytes in
            policyChainGenesisHash.withUnsafeBytes { genesisBytes in checkpoint.withUnsafeBytes { checkpointBytes in
                invoke(proofBytes.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(proofBytes.count),
                    networkBytes.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(networkBytes.count),
                    genesisBytes.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(genesisBytes.count),
                    checkpointBytes.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(checkpointBytes.count),
                    &page, &pageLength, &promoted, &promotedLength)
            }}
        }}
        guard status == 0 else { throw ValidationFeeFinalityErrorV2.nativeRejected(status) }
        guard let page, let promoted, page != promoted,
              pageLength > 0, pageLength <= maximumPageJSONBytes,
              promotedLength > 0, promotedLength <= maximumCheckpointBytes else {
            throw ValidationFeeFinalityErrorV2.invalidNativeOutput
        }
        let pageJSON = Data(bytes: page, count: Int(pageLength))
        try validatePageJSONBytes(pageJSON)
        return .init(pageJSON: pageJSON,
                     promotedCheckpoint: Data(bytes: promoted, count: Int(promotedLength)))
        #else
        throw ValidationFeeFinalityErrorV2.bridgeUnavailable
        #endif
    }
}
