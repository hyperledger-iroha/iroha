import Foundation

/// Errors surfaced while constructing a registration or binding a policy to an account.
public enum MultisigSpecBuilderError: Error, LocalizedError, Equatable {
    case thresholdNotSet
    case transactionTtlMissing
    case transactionTtlZero
    case policyTooLarge
    case accountMismatch

    public var errorDescription: String? {
        switch self {
        case .thresholdNotSet:
            return "Multisig threshold must be configured before building a spec."
        case .transactionTtlMissing:
            return "Multisig specs require a transaction TTL."
        case .transactionTtlZero:
            return "Transaction TTL must be greater than zero."
        case .policyTooLarge:
            return "Multisig policy exceeds the 262,144-byte encoded policy limit."
        case .accountMismatch:
            return "Multisig policy does not control the supplied account."
        }
    }
}

/// Errors surfaced when validating multisig proposal TTL overrides against the policy cap.
public enum MultisigProposalTtlError: Error, LocalizedError, Equatable {
    case overrideExceedsPolicy(requested: UInt64, cap: UInt64)

    public var errorDescription: String? {
        switch self {
        case let .overrideExceedsPolicy(requested, cap):
            return "Requested multisig TTL \(requested) ms exceeds the policy cap \(cap) ms; choose a value at or below the cap."
        }
    }
}

extension MusubiSignerPolicyV1 {
    /// MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 counts the bare canonical Norito policy.
    func requireStoredSize() throws {
        let limit = 262_144
        // Every key byte occupies two bytes. Reject large inputs before allocating the encoding.
        var remaining = limit / 2
        for member in members {
            remaining -= member.publicKeyPayload.count
            guard remaining >= 0 else { throw MultisigSpecBuilderError.policyTooLarge }
        }
        guard try musubiSignerPolicyBareV1(self).count <= limit else {
            throw MultisigSpecBuilderError.policyTooLarge
        }
    }
}

/// The same V1 policy controls registration, the resolved account and the Torii spec response.
public struct MultisigSpecPayload: Codable, Equatable, Sendable {
    public let policy: MusubiSignerPolicyV1
    public let transactionTtlMs: UInt64
    private let accountBytes: Data

    private enum CodingKeys: String, CodingKey {
        case policy
        case transactionTtlMs = "transaction_ttl_ms"
    }

    public init(policy: MusubiSignerPolicyV1, transactionTtlMs: UInt64) throws {
        guard transactionTtlMs > 0 else { throw MultisigSpecBuilderError.transactionTtlZero }
        try policy.requireStoredSize()
        self.accountBytes = try policy.accountAddress().canonicalBytes()
        self.policy = policy
        self.transactionTtlMs = transactionTtlMs
    }

    public init(from decoder: Decoder) throws {
        try requireExactJSONFields(from: decoder,
                                   required: ["policy", "transaction_ttl_ms"],
                                   debugName: "MultisigSpec")
        let container = try decoder.container(keyedBy: CodingKeys.self)
        try self.init(
            policy: container.decode(MusubiSignerPolicyV1.self, forKey: .policy),
            transactionTtlMs: decodeExactJSONUInt64(container, forKey: .transactionTtlMs,
                                                   userInfo: decoder.userInfo, field: "transaction_ttl_ms")
        )
    }

    /// Derive the registration target from the policy independently of the TTL.
    public func accountAddress() throws -> AccountAddress {
        try AccountAddress.fromCanonicalBytes(accountBytes)
    }

    func requireAccount(_ literal: String) throws {
        guard try exactCanonicalToriiAccountAddress(literal).address.canonicalBytes() == accountBytes else {
            throw MultisigSpecBuilderError.accountMismatch
        }
    }

    public func encodeJSON(prettyPrinted: Bool = false) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        if prettyPrinted { encoder.outputFormatting.insert(.prettyPrinted) }
        return try encoder.encode(self)
    }
}

/// Preview of a multisig proposal TTL using the policy cap as an upper bound.
public struct MultisigProposalTtlPreview: Equatable {
    /// TTL that will be applied to the proposal after enforcing the policy cap.
    public let effectiveTtlMs: UInt64
    /// Maximum TTL allowed by the multisig policy.
    public let policyCapMs: UInt64
    /// Approximate expiry timestamp in milliseconds since the Unix epoch (saturates at `UInt64.max` on overflow).
    public let expiresAtMs: UInt64
    /// `true` when a requested TTL exceeded the policy cap and was clamped.
    public let wasCapped: Bool
}

public extension MultisigSpecPayload {
    /// Returns a TTL preview for multisig proposals and relayers.
    ///
    /// The TTL is clamped to the policy's `transactionTtlMs` and the resulting
    /// expiry is computed relative to `now`. Use the `wasCapped` flag to surface
    /// UX hints when a requested TTL would be rejected by the node.
    /// - Parameters:
    ///   - requestedTtlMs: Optional TTL override for the proposal.
    ///   - now: Clock reference for the expiry calculation (defaults to `Date()`).
    /// - Returns: A `MultisigProposalTtlPreview` describing the effective TTL and expiry.
    func previewProposalExpiry(requestedTtlMs: UInt64?, now: Date = Date()) -> MultisigProposalTtlPreview {
        let cap = transactionTtlMs
        let requested = requestedTtlMs ?? cap
        let effective = min(requested, cap)
        let wasCapped = requested > cap

        let nowMs = clampedUnixEpochMilliseconds(now)
        let (expiresAtMs, overflow) = nowMs.addingReportingOverflow(effective)

        return MultisigProposalTtlPreview(
            effectiveTtlMs: effective,
            policyCapMs: cap,
            expiresAtMs: overflow ? UInt64.max : expiresAtMs,
            wasCapped: wasCapped
        )
    }

    /// Validates a requested TTL against the policy cap, returning the preview when accepted.
    /// - Parameters:
    ///   - requestedTtlMs: Optional TTL override for the proposal.
    ///   - now: Clock reference for expiry calculations (defaults to `Date()`).
    /// - Throws: `MultisigProposalTtlError.overrideExceedsPolicy` when the override exceeds the policy cap.
    func enforceProposalExpiry(requestedTtlMs: UInt64?, now: Date = Date()) throws -> MultisigProposalTtlPreview {
        if let requested = requestedTtlMs, requested > transactionTtlMs {
            throw MultisigProposalTtlError.overrideExceedsPolicy(requested: requested,
                                                                 cap: transactionTtlMs)
        }
        return previewProposalExpiry(requestedTtlMs: requestedTtlMs, now: now)
    }
}

private func clampedUnixEpochMilliseconds(_ date: Date) -> UInt64 {
    let seconds = date.timeIntervalSince1970
    guard !seconds.isNaN, seconds > 0 else { return 0 }
    guard seconds.isFinite else { return UInt64.max }
    let milliseconds = seconds * 1_000
    guard milliseconds.isFinite, milliseconds < Double(UInt64.max) else {
        return UInt64.max
    }
    return UInt64(exactly: milliseconds.rounded(.towardZero)) ?? UInt64.max
}

/// Build a registration from canonical public-key multihashes and UInt16 weights.
public final class MultisigSpecBuilder {
    private var members: [(publicKey: String, weight: UInt16)] = []
    private var threshold: UInt16?
    private var transactionTtlMs: UInt64?

    public init() {}

    @discardableResult
    public func setThreshold(_ threshold: UInt16) -> MultisigSpecBuilder {
        self.threshold = threshold
        return self
    }

    @discardableResult
    public func setTransactionTtl(milliseconds ttl: UInt64) -> MultisigSpecBuilder {
        transactionTtlMs = ttl
        return self
    }

    /// Duplicate public keys fail at build time, even if their weights differ.
    @discardableResult
    public func addMember(publicKey: String, weight: UInt16) -> MultisigSpecBuilder {
        members.append((publicKey, weight))
        return self
    }

    @discardableResult
    public func removeMember(publicKey: String) -> MultisigSpecBuilder {
        members.removeAll { $0.publicKey == publicKey }
        return self
    }

    public func build() throws -> MultisigSpecPayload {
        guard let threshold else { throw MultisigSpecBuilderError.thresholdNotSet }
        guard let ttl = transactionTtlMs else { throw MultisigSpecBuilderError.transactionTtlMissing }
        guard ttl > 0 else { throw MultisigSpecBuilderError.transactionTtlZero }
        let canonical = try members.map {
            try MusubiSignerPolicyMemberV1(publicKey: $0.publicKey, weight: $0.weight)
        }.sorted { $0.canonicalOrderKey.lexicographicallyPrecedes($1.canonicalOrderKey) }
        return try MultisigSpecPayload(
            policy: MusubiSignerPolicyV1(threshold: threshold, members: canonical),
            transactionTtlMs: ttl
        )
    }

    public func encodeJSON(prettyPrinted: Bool = false) throws -> Data {
        try build().encodeJSON(prettyPrinted: prettyPrinted)
    }
}
