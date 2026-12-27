import Foundation

/// Deterministic exponential back-off policy for Connect transports.
///
/// Mirrors `iroha_torii_shared::connect_retry::policy` so the Swift SDK shares
/// the same retry envelope as Rust, Android, and JavaScript implementations.
public struct ConnectRetryPolicy: Sendable {
    public static let defaultBaseDelayMillis: UInt64 = 5_000
    public static let defaultMaxDelayMillis: UInt64 = 60_000

    private static let gamma: UInt64 = 0x9E37_79B9_7F4A_7C15
    private static let attemptMix: UInt64 = 0xD1B5_4A32_D192_ED03
    private static let seedInit: UInt64 = 0xA076_1D64_78BD_642F

    public let baseDelayMillis: UInt64
    public let maxDelayMillis: UInt64

    public init(baseDelayMillis: UInt64 = ConnectRetryPolicy.defaultBaseDelayMillis,
                maxDelayMillis: UInt64 = ConnectRetryPolicy.defaultMaxDelayMillis) {
        self.baseDelayMillis = baseDelayMillis
        self.maxDelayMillis = maxDelayMillis
    }

    /// Maximum (capped) delay for the provided attempt.
    public func capMillis(forAttempt attempt: UInt32) -> UInt64 {
        guard baseDelayMillis > 0 else { return 0 }
        // Each doubling consumes one leading zero before the product overflows.
        guard attempt <= baseDelayMillis.leadingZeroBitCount else { return maxDelayMillis }
        return min(baseDelayMillis << attempt, maxDelayMillis)
    }

    /// Deterministic delay in milliseconds for `attempt` given `seed`.
    public func delayMillis(forAttempt attempt: UInt32, seed: Data) -> UInt64 {
        let cap = capMillis(forAttempt: attempt)
        guard cap > 0 else { return 0 }
        let sample = ConnectRetryPolicy.deterministicSample(seed: seed, attempt: attempt)
        return cap == .max ? sample : sample % (cap + 1)
    }

    /// Deterministic delay represented as seconds.
    public func delay(forAttempt attempt: UInt32, seed: Data) -> TimeInterval {
        TimeInterval(delayMillis(forAttempt: attempt, seed: seed)) / 1_000
    }

    private static func deterministicSample(seed: Data, attempt: UInt32) -> UInt64 {
        var state = seedInit
        for start in stride(from: seed.startIndex, to: seed.endIndex, by: 8) {
            let end = min(start + 8, seed.endIndex)
            var word: UInt64 = 0
            for (offset, byte) in seed[start..<end].enumerated() {
                word |= UInt64(byte) << (offset * 8)
            }
            state = splitmix64((state &+ gamma) ^ (word &* gamma))
        }
        return splitmix64((state &+ gamma) ^ (UInt64(attempt) &* attemptMix))
    }

    private static func splitmix64(_ x: UInt64) -> UInt64 {
        var z = x
        z ^= z >> 30
        z &*= 0xBF58_476D_1CE4_E5B9
        z ^= z >> 27
        z &*= 0x94D0_49BB_1331_11EB
        z ^= z >> 31
        return z
    }
}
