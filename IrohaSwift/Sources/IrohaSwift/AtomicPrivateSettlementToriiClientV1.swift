import Foundation

private final class AtomicPrivateSettlementRejectRedirectDelegateV1: NSObject,
    URLSessionTaskDelegate, @unchecked Sendable
{
    static let shared = AtomicPrivateSettlementRejectRedirectDelegateV1()

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}

/// Authentication class required by one atomic-private-settlement operation.
public enum AtomicPrivateSettlementAuthV1: String, Sendable, CaseIterable {
    /// Exact sponsor-account canonical request signature.
    case sponsor = "SPONSOR"
    /// Exact validator or auditor identity request signature.
    case roleIdentity = "ROLE_IDENTITY"
    /// Public redacted query with no identity material.
    case `public` = "PUBLIC"
}

/// Closed prepared-request catalog for atomic private settlement V1.
public enum AtomicPrivateSettlementOperationV1: String, Sendable, CaseIterable {
    case availabilityShare = "AVAILABILITY_SHARE"
    case prepareVote = "PREPARE_VOTE"
    case commitVote = "COMMIT_VOTE"
    case phaseCertificate = "PHASE_CERTIFICATE"
    case legUpload = "LEG_UPLOAD"
    case auditorCapsule = "AUDITOR_CAPSULE"
    case retainedProof = "RETAINED_PROOF"
    case retainedCapsule = "RETAINED_CAPSULE"
    case auditApproval = "AUDIT_APPROVAL"
    case bundleSubmit = "BUNDLE_SUBMIT"

    /// Exact Torii path, with a payload placeholder for governed-auditor operations.
    public var path: String {
        switch self {
        case .availabilityShare:
            return "/v1/nexus/private-settlements/legs/availability-shares"
        case .prepareVote:
            return "/v1/nexus/private-settlements/phases/prepare-votes"
        case .commitVote:
            return "/v1/nexus/private-settlements/phases/commit-votes"
        case .phaseCertificate:
            return "/v1/nexus/private-settlements/phases/certificates"
        case .legUpload:
            return "/v1/nexus/private-settlements/legs"
        case .retainedProof:
            return "/v1/nexus/private-settlements/legs/{payload_digest}/retained-proof"
        case .retainedCapsule:
            return "/v1/nexus/private-settlements/legs/{payload_digest}/retained-capsule"
        case .auditorCapsule:
            return "/v1/nexus/private-settlements/legs/{payload_digest}/audit-capsule"
        case .auditApproval:
            return "/v1/nexus/private-settlements/legs/{payload_digest}/audit-approvals"
        case .bundleSubmit:
            return "/v1/nexus/private-settlements/bundles"
        }
    }

    /// Exact identity class required by this operation.
    public var auth: AtomicPrivateSettlementAuthV1 {
        switch self {
        case .auditorCapsule, .auditApproval, .retainedProof, .retainedCapsule: return .roleIdentity
        default: return .sponsor
        }
    }

    fileprivate var topLevelFields: Set<String> {
        switch self {
        case .availabilityShare: return ["material"]
        case .prepareVote: return ["manifest", "payload_digest"]
        case .commitVote: return ["payload_digest", "barrier"]
        case .phaseCertificate: return ["manifest", "payload_digest", "certificate"]
        case .legUpload:
            return ["manifest", "audit_policy", "committee_authority", "payload"]
        case .retainedProof: return ["manifest", "availability"]
        case .retainedCapsule: return ["manifest", "availability", "audit_policy"]
        case .auditorCapsule: return ["audit_policy"]
        case .auditApproval: return ["audit_policy", "approval"]
        case .bundleSubmit: return ["transaction"]
        }
    }

    fileprivate var maximumRequestBytes: Int {
        switch self {
        case .availabilityShare, .legUpload: return 32 * 1024 * 1024
        case .prepareVote, .commitVote, .phaseCertificate, .bundleSubmit:
            return 8 * 1024 * 1024
        case .auditorCapsule: return 1024 * 1024
        case .auditApproval: return 2 * 1024 * 1024
        case .retainedProof, .retainedCapsule:
            return AtomicPrivateSettlementNativeResponseVerifierV1.maximumRetainedRequestBytes
        }
    }
}

/// Failure from the exact-route atomic-private-settlement client.
public enum AtomicPrivateSettlementClientErrorV1: Error, Equatable, LocalizedError, Sendable {
    case invalidIdentifier
    case invalidPreparedRequest
    case operationSubstitution
    case invalidBaseURL
    case forbiddenHeader(String)
    case invalidResponse
    case responseTooLarge
    case responseSubstitution
    case httpStatus(Int, String?)
    case transport

    public var errorDescription: String? {
        switch self {
        case .invalidIdentifier:
            return "Atomic private settlement identifier is not one exact marked 32-byte hash."
        case .invalidPreparedRequest:
            return "Atomic private settlement request is not a bounded strict native-prepared JSON object."
        case .operationSubstitution:
            return "Prepared atomic private settlement request cannot be sent to this operation."
        case .invalidBaseURL:
            return "Atomic private settlement Torii base URL must be an HTTP(S) URL without query or fragment."
        case let .forbiddenHeader(name):
            return "Atomic private settlement header \(name) is generated by the exact-route client."
        case .invalidResponse:
            return "Atomic private settlement response violated its strict redacted JSON contract."
        case .responseTooLarge:
            return "Atomic private settlement response exceeded its route limit."
        case .responseSubstitution:
            return "Atomic private settlement response identifier was substituted."
        case let .httpStatus(code, rejectCode):
            let suffix = rejectCode.map { "; reject_code=\($0)" } ?? ""
            return "Atomic private settlement request failed with HTTP \(code)\(suffix)."
        case .transport:
            return "Atomic private settlement transport failed."
        }
    }
}

/// Immutable 32-byte Iroha hash identity used in settlement paths and response binding.
public struct AtomicPrivateSettlementIdentifierV1: Hashable, Sendable,
    CustomStringConvertible
{
    private let storage: Data

    /// Validate one exact marked 32-byte Iroha hash.
    public init(bytes: Data) throws {
        guard bytes.count == 32, let last = bytes.last, last & 1 == 1 else {
            throw AtomicPrivateSettlementClientErrorV1.invalidIdentifier
        }
        storage = bytes
    }

    /// Parse a raw 64-digit hash or one exact canonical Norito JSON hash literal.
    public init(_ value: String) throws {
        guard value == value.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else {
            throw AtomicPrivateSettlementClientErrorV1.invalidIdentifier
        }
        if value.utf8.count == 64, value.utf8.allSatisfy(Self.isHex),
           let bytes = Self.decodeHex(value)
        {
            try self.init(bytes: bytes)
            return
        }
        let networkHash: NetworkId
        do {
            networkHash = try NetworkId(literal: value)
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.invalidIdentifier
        }
        try self.init(bytes: networkHash.bytes)
    }

    /// Exact lowercase raw hexadecimal component accepted in Torii paths.
    public var pathComponent: String { storage.map { String(format: "%02x", $0) }.joined() }

    /// Exact canonical Norito JSON hash literal used by response DTOs.
    public var jsonLiteral: String { (try? NetworkId(bytes: storage).literal) ?? "" }

    /// Defensive copy of the exact identity.
    public var bytes: Data { Data(storage) }

    public var description: String { pathComponent }

    private static func isHex(_ byte: UInt8) -> Bool {
        (0x30...0x39).contains(byte) || (0x41...0x46).contains(byte)
            || (0x61...0x66).contains(byte)
    }

    private static func decodeHex(_ value: String) -> Data? {
        let bytes = Array(value.utf8)
        guard bytes.count == 64 else { return nil }
        var output = Data(capacity: 32)
        for index in stride(from: 0, to: bytes.count, by: 2) {
            guard let high = nibble(bytes[index]), let low = nibble(bytes[index + 1]) else {
                return nil
            }
            output.append((high << 4) | low)
        }
        return output
    }

    private static func nibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 0x30...0x39: return byte - 0x30
        case 0x41...0x46: return byte - 0x41 + 10
        case 0x61...0x66: return byte - 0x61 + 10
        default: return nil
        }
    }
}

/// Operation-tagged JSON body prepared by the native Rust wallet/coordinator.
public final class AtomicPrivateSettlementPreparedRequestV1: @unchecked Sendable,
    CustomStringConvertible
{
    public let operation: AtomicPrivateSettlementOperationV1
    private let lock = NSLock()
    private var storage: Data?

    /// Validate strict UTF-8 JSON and bind it to exactly one operation.
    public init(
        operation: AtomicPrivateSettlementOperationV1,
        nativePreparedJSON: Data
    ) throws {
        guard !nativePreparedJSON.isEmpty,
              nativePreparedJSON.count <= operation.maximumRequestBytes else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        do {
            try StrictJSONDuplicateKeyRejector.rejectDuplicateObjectKeys(
                in: nativePreparedJSON,
                requireAllNumbersInteger: true
            )
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        let object: Any
        do {
            object = try JSONSerialization.jsonObject(
                with: nativePreparedJSON,
                options: [.fragmentsAllowed]
            )
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        guard let fields = object as? [String: Any],
              Set(fields.keys) == operation.topLevelFields else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        self.operation = operation
        storage = nativePreparedJSON
    }

    /// Obtain one defensive copy for exact request signing and dispatch.
    public func bytes() throws -> Data {
        lock.lock()
        defer { lock.unlock() }
        guard let storage else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        return Data(storage)
    }

    /// Erase the SDK-owned body copy. Native witness memory is never stored here.
    public func close() {
        lock.lock()
        defer { lock.unlock() }
        let byteCount = storage?.count ?? 0
        storage?.resetBytes(in: 0..<byteCount)
        storage = nil
    }

    deinit { close() }

    public var description: String {
        "AtomicPrivateSettlementPreparedRequestV1(operation=\(operation.rawValue), body=[REDACTED])"
    }
}

/// Bounded exact JSON response whose inner proof/capsule material remains opaque to Swift.
public final class AtomicPrivateSettlementJSONResponseV1: @unchecked Sendable,
    CustomStringConvertible
{
    public let route: String
    private let lock = NSLock()
    private var storage: Data?

    fileprivate init(route: String, bytes: Data) {
        self.route = route
        storage = bytes
    }

    /// Defensive copy suitable for the native wallet or auditor worker.
    public func bytes() throws -> Data {
        lock.lock()
        defer { lock.unlock() }
        guard let storage else {
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        return Data(storage)
    }

    /// Erase the SDK-owned response copy.
    public func close() {
        lock.lock()
        defer { lock.unlock() }
        let byteCount = storage?.count ?? 0
        storage?.resetBytes(in: 0..<byteCount)
        storage = nil
    }

    deinit { close() }

    public var description: String {
        "AtomicPrivateSettlementJSONResponseV1(route=\(route), body=[REDACTED])"
    }
}

/// Exact-route V1 client for prepared-leg, audit, coordination, and redacted query workflows.
public final class AtomicPrivateSettlementToriiClientV1: @unchecked Sendable {
    private enum NativeResponseVerificationV1 {
        case committeeProof(AtomicPrivateSettlementIdentifierV1)
        case retainedRead(
            AtomicPrivateSettlementOperationV1,
            AtomicPrivateSettlementIdentifierV1,
            requestJSON: Data
        )
        case auditorCapsule(
            AtomicPrivateSettlementIdentifierV1,
            requestJSON: Data,
            auditorSigningKey: String
        )
        case auditApproval(
            AtomicPrivateSettlementIdentifierV1,
            requestJSON: Data,
            auditorSigningKey: String
        )
    }

    private static let smallResponseMaximumBytes = 1024 * 1024
    private static let bundleResponseMaximumBytes = 8 * 1024 * 1024
    private static let restrictedResponseMaximumBytes = 32 * 1024 * 1024

    private static func sanitizedRejectCode(_ value: String?) -> String? {
        guard let value,
              (1 ... 128).contains(value.utf8.count),
              value.utf8.allSatisfy({ byte in
                  (48 ... 57).contains(byte)
                      || (65 ... 90).contains(byte)
                      || (97 ... 122).contains(byte)
                      || byte == 45
                      || byte == 46
                      || byte == 58
                      || byte == 95
              }) else {
            return nil
        }
        return value
    }

    public let baseURL: URL
    public let localSigningContext: ToriiLocalSigningContext
    public let defaultHeaders: [String: String]
    public let timeout: TimeInterval
    private let session: URLSession
    private let responseVerifier: any AtomicPrivateSettlementResponseVerifyingV1
    private let canonicalRequestFreshness: ToriiCanonicalRequestFreshness

    public init(
        baseURL: URL,
        localSigningContext: ToriiLocalSigningContext,
        session: URLSession = .shared,
        timeout: TimeInterval = 30,
        defaultHeaders: [String: String] = [:],
        canonicalRequestFreshness: ToriiCanonicalRequestFreshness = .system,
        responseVerifier: any AtomicPrivateSettlementResponseVerifyingV1 =
            AtomicPrivateSettlementNativeResponseVerifierV1()
    ) throws {
        guard let scheme = baseURL.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              baseURL.query == nil,
              baseURL.fragment == nil else {
            throw AtomicPrivateSettlementClientErrorV1.invalidBaseURL
        }
        guard timeout >= 0, timeout.isFinite else {
            throw AtomicPrivateSettlementClientErrorV1.invalidBaseURL
        }
        let forbidden = Self.forbiddenDefaultHeaders
        if let name = defaultHeaders.keys.first(where: { forbidden.contains($0.lowercased()) }) {
            throw AtomicPrivateSettlementClientErrorV1.forbiddenHeader(name)
        }
        self.baseURL = baseURL.hasDirectoryPath ? baseURL : baseURL.appendingPathComponent("")
        self.localSigningContext = localSigningContext
        self.session = session
        self.timeout = timeout
        self.defaultHeaders = defaultHeaders
        self.canonicalRequestFreshness = canonicalRequestFreshness
        self.responseVerifier = responseVerifier
    }

    public func requestAvailabilityShare(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.availabilityShare, request: request, auth: sponsorAuth)
    }

    public func requestPrepareVote(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.prepareVote, request: request, auth: sponsorAuth)
    }

    public func requestCommitVote(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.commitVote, request: request, auth: sponsorAuth)
    }

    public func persistPhaseCertificate(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.phaseCertificate, request: request, auth: sponsorAuth)
    }

    public func uploadLeg(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.legUpload, request: request, auth: sponsorAuth)
    }

    /// Submit one exact sponsor-signed Prepare-lock registration, finalization, or abort carrier.
    public func submitBundle(
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await sponsorMutation(.bundleSubmit, request: request, auth: sponsorAuth)
    }

    public func submitAuditApproval(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        request: AtomicPrivateSettlementPreparedRequestV1,
        auditorSigningContext: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        guard auditorSigningContext.networkId == localSigningContext.networkId else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        guard request.operation == .auditApproval else {
            throw AtomicPrivateSettlementClientErrorV1.operationSubstitution
        }
        let path = request.operation.path.replacingOccurrences(
            of: "{payload_digest}",
            with: payloadDigest.pathComponent
        )
        let body = try request.bytes()
        let approvalContext = try Self.auditApprovalRequestContext(body)
        guard approvalContext.networkId == localSigningContext.networkId else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        return try await mutation(
            path: path,
            body: body,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: "payload_digest",
            approvalContext: approvalContext,
            nativeVerification: .auditApproval(
                payloadDigest,
                requestJSON: body,
                auditorSigningKey: auditorSigningContext.publicKey
            )
        ) { target in
            try auditorSigningContext.buildHeaders(method: "POST", url: target, body: body)
        }
    }

    public func getLegStatus(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        let path = "/v1/nexus/private-settlements/legs/\(payloadDigest.pathComponent)/status"
        return try await get(
            path: path,
            maximumBytes: Self.smallResponseMaximumBytes,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: "payload_digest"
        ) { target in
            try self.sponsorHeaders(method: "GET", target: target, body: Data(), auth: sponsorAuth)
        }
    }

    /// Recover the persisted Prepare and Commit certificates for one local leg.
    public func getPhaseCertificates(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        sponsorAuth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        let path =
            "/v1/nexus/private-settlements/legs/\(payloadDigest.pathComponent)/phase-certificates"
        return try await get(
            path: path,
            maximumBytes: Self.smallResponseMaximumBytes,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: "payload_digest"
        ) { target in
            try self.sponsorHeaders(method: "GET", target: target, body: Data(), auth: sponsorAuth)
        }
    }

    public func getCommitteeProof(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        validatorSigningContext: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        guard validatorSigningContext.networkId == localSigningContext.networkId else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        let path =
            "/v1/nexus/private-settlements/legs/\(payloadDigest.pathComponent)/committee-proof"
        return try await get(
            path: path,
            maximumBytes: Self.restrictedResponseMaximumBytes,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: nil,
            nativeVerification: .committeeProof(payloadDigest)
        ) { target in
            try validatorSigningContext.buildHeaders(method: "GET", url: target)
        }
    }

    /// Read the proof bytes held by a committee validator under the requested availability certificate.
    public func getRetainedProof(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        request: AtomicPrivateSettlementPreparedRequestV1,
        validatorSigningContext: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await retainedRead(.retainedProof, payloadDigest, request, validatorSigningContext)
    }

    /// Read the retained encrypted capsule under the current governed auditor policy.
    public func getRetainedCapsule(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        request: AtomicPrivateSettlementPreparedRequestV1,
        auditorSigningContext: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await retainedRead(.retainedCapsule, payloadDigest, request, auditorSigningContext)
    }

    private func retainedRead(
        _ operation: AtomicPrivateSettlementOperationV1,
        _ payloadDigest: AtomicPrivateSettlementIdentifierV1,
        _ request: AtomicPrivateSettlementPreparedRequestV1,
        _ signer: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        guard signer.networkId == localSigningContext.networkId else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        guard request.operation == operation else {
            throw AtomicPrivateSettlementClientErrorV1.operationSubstitution
        }
        let body = try request.bytes()
        let path = operation.path.replacingOccurrences(of: "{payload_digest}", with: payloadDigest.pathComponent)
        return try await mutation(
            path: path,
            body: body,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: nil,
            nativeVerification: .retainedRead(operation, payloadDigest, requestJSON: body)
        ) { target in
            try signer.buildHeaders(method: "POST", url: target, body: body)
        }
    }

    public func getAuditorCapsule(
        payloadDigest: AtomicPrivateSettlementIdentifierV1,
        request: AtomicPrivateSettlementPreparedRequestV1,
        auditorSigningContext: ToriiOperatorSigningContext
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        guard auditorSigningContext.networkId == localSigningContext.networkId else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        guard request.operation == .auditorCapsule else {
            throw AtomicPrivateSettlementClientErrorV1.operationSubstitution
        }
        let path = request.operation.path.replacingOccurrences(
            of: "{payload_digest}",
            with: payloadDigest.pathComponent
        )
        let body = try request.bytes()
        return try await mutation(
            path: path,
            body: body,
            expectedIdentifier: payloadDigest,
            expectedIdentifierField: nil,
            nativeVerification: .auditorCapsule(
                payloadDigest,
                requestJSON: body,
                auditorSigningKey: auditorSigningContext.publicKey
            )
        ) { target in
            try auditorSigningContext.buildHeaders(method: "POST", url: target, body: body)
        }
    }

    public func getBundleStatus(
        bundleId: AtomicPrivateSettlementIdentifierV1
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await get(
            path: "/v1/nexus/private-settlements/bundles/\(bundleId.pathComponent)",
            maximumBytes: Self.bundleResponseMaximumBytes,
            expectedIdentifier: bundleId,
            expectedIdentifierField: nil,
            headers: nil
        )
    }

    /// Pending means this node has no public terminal outcome; local lifecycle is a separate query.
    public func getBundleReceipt(
        bundleId: AtomicPrivateSettlementIdentifierV1
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        try await get(
            path: "/v1/nexus/private-settlements/bundles/\(bundleId.pathComponent)/receipt",
            maximumBytes: Self.restrictedResponseMaximumBytes,
            expectedIdentifier: bundleId,
            expectedIdentifierField: nil,
            headers: nil
        )
    }

    private func sponsorMutation(
        _ operation: AtomicPrivateSettlementOperationV1,
        request: AtomicPrivateSettlementPreparedRequestV1,
        auth: ToriiCanonicalRequestAuth
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        guard request.operation == operation else {
            throw AtomicPrivateSettlementClientErrorV1.operationSubstitution
        }
        let body = try request.bytes()
        return try await mutation(
            path: operation.path,
            body: body,
            expectedIdentifier: nil,
            expectedIdentifierField: nil
        ) { target in
            try self.sponsorHeaders(method: "POST", target: target, body: body, auth: auth)
        }
    }

    private func mutation(
        path: String,
        body: Data,
        expectedIdentifier: AtomicPrivateSettlementIdentifierV1?,
        expectedIdentifierField: String?,
        approvalContext: AuditApprovalRequestContextV1? = nil,
        nativeVerification: NativeResponseVerificationV1? = nil,
        headers: (URL) throws -> [String: String]
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        let target = try targetURL(path)
        var request = baseRequest(target: target, method: "POST", body: body)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        for (name, value) in try headers(target) {
            request.setValue(value, forHTTPHeaderField: name)
        }
        return try await execute(
            request,
            route: path,
            maximumBytes: Self.restrictedResponseMaximumBytes,
            expectedIdentifier: expectedIdentifier,
            expectedIdentifierField: expectedIdentifierField,
            approvalContext: approvalContext,
            nativeVerification: nativeVerification
        )
    }

    private func get(
        path: String,
        maximumBytes: Int,
        expectedIdentifier: AtomicPrivateSettlementIdentifierV1?,
        expectedIdentifierField: String?,
        nativeVerification: NativeResponseVerificationV1? = nil,
        headers: ((URL) throws -> [String: String])?
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        let target = try targetURL(path)
        var request = baseRequest(target: target, method: "GET", body: Data())
        if let headers {
            for (name, value) in try headers(target) {
                request.setValue(value, forHTTPHeaderField: name)
            }
        }
        return try await execute(
            request,
            route: path,
            maximumBytes: maximumBytes,
            expectedIdentifier: expectedIdentifier,
            expectedIdentifierField: expectedIdentifierField,
            nativeVerification: nativeVerification
        )
    }

    private func execute(
        _ request: URLRequest,
        route: String,
        maximumBytes: Int,
        expectedIdentifier: AtomicPrivateSettlementIdentifierV1?,
        expectedIdentifierField: String?,
        approvalContext: AuditApprovalRequestContextV1? = nil,
        nativeVerification: NativeResponseVerificationV1? = nil
    ) async throws -> AtomicPrivateSettlementJSONResponseV1 {
        if let violation = IrohaTransportSecurity.httpViolation(
            context: "AtomicPrivateSettlementToriiClientV1",
            baseURL: baseURL,
            targetURL: request.url ?? baseURL,
            headers: request.allHTTPHeaderFields ?? [:],
            body: request.httpBody
        ) {
            throw ToriiClientError.invalidPayload(violation)
        }
        if nativeVerification != nil {
            do {
                if case .retainedRead = nativeVerification {
                    try responseVerifier.requireRetainedReadsAvailable()
                } else {
                    try responseVerifier.requireAvailable()
                }
            } catch {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
        }
        let bytes: URLSession.AsyncBytes
        let response: URLResponse
        do {
            (bytes, response) = try await session.bytes(
                for: request,
                delegate: AtomicPrivateSettlementRejectRedirectDelegateV1.shared
            )
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.transport
        }
        guard let http = response as? HTTPURLResponse else {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        guard http.url?.absoluteString == request.url?.absoluteString else {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.responseSubstitution
        }
        guard (200..<300).contains(http.statusCode) else {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.httpStatus(
                http.statusCode,
                Self.sanitizedRejectCode(
                    http.value(forHTTPHeaderField: "x-iroha-reject-code")
                )
            )
        }
        let expectedStatus = route.hasSuffix("/bundles") ? 202 : 200
        guard http.statusCode == expectedStatus else {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        guard http.value(forHTTPHeaderField: "Content-Type") == "application/json" else {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        if let contentEncoding = http.value(forHTTPHeaderField: "Content-Encoding"),
           contentEncoding.trimmingCharacters(in: .whitespacesAndNewlines)
               .caseInsensitiveCompare("identity") != .orderedSame {
            bytes.task.cancel()
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        let data: Data
        do {
            data = try await MusubiToriiClientV1.collectBoundedResponseBody(
                bytes,
                response: http,
                maximumBytes: maximumBytes,
                cancel: { bytes.task.cancel() }
            )
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.responseTooLarge
        }
        let object = try Self.strictObject(data)
        try Self.validateRouteShape(
            route: route,
            object: object,
            expectedIdentifier: expectedIdentifier,
            expectedIdentifierField: expectedIdentifierField,
            expectedNetworkId: localSigningContext.networkId.literal,
            approvalContext: approvalContext
        )
        do {
            switch nativeVerification {
            case let .committeeProof(payloadDigest):
                try responseVerifier.verifyCommitteeProof(
                    responseJSON: data,
                    expectedNetworkID: localSigningContext.networkId.bytes,
                    requestedPayloadDigest: payloadDigest.bytes
                )
            case let .retainedRead(operation, payloadDigest, requestJSON):
                try responseVerifier.verifyRetainedRead(
                    operation: operation,
                    responseJSON: data,
                    requestJSON: requestJSON,
                    expectedNetworkID: localSigningContext.networkId.bytes,
                    requestedPayloadDigest: payloadDigest.bytes
                )
            case let .auditorCapsule(payloadDigest, requestJSON, auditorSigningKey):
                try responseVerifier.verifyAuditorCapsule(
                    responseJSON: data,
                    requestJSON: requestJSON,
                    expectedNetworkID: localSigningContext.networkId.bytes,
                    requestedPayloadDigest: payloadDigest.bytes,
                    auditorSigningKey: auditorSigningKey
                )
            case let .auditApproval(payloadDigest, requestJSON, auditorSigningKey):
                try responseVerifier.verifyAuditApproval(
                    responseJSON: data,
                    requestJSON: requestJSON,
                    expectedNetworkID: localSigningContext.networkId.bytes,
                    requestedPayloadDigest: payloadDigest.bytes,
                    auditorSigningKey: auditorSigningKey
                )
            case nil:
                break
            }
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        return AtomicPrivateSettlementJSONResponseV1(route: route, bytes: data)
    }

    private func sponsorHeaders(
        method: String,
        target: URL,
        body: Data,
        auth: ToriiCanonicalRequestAuth
    ) throws -> [String: String] {
        try ToriiCanonicalRequest.buildHeaders(
            method: method,
            url: target,
            body: body,
            accountId: auth.accountId,
            privateKey: auth.privateKey,
            networkId: localSigningContext.networkId,
            timestampMs: canonicalRequestFreshness.timestampMs(),
            nonce: canonicalRequestFreshness.nonce()
        )
    }

    private func baseRequest(target: URL, method: String, body: Data) -> URLRequest {
        var request = URLRequest(url: target, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = method
        request.timeoutInterval = timeout
        if !body.isEmpty { request.httpBody = body }
        for (name, value) in defaultHeaders { request.setValue(value, forHTTPHeaderField: name) }
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        request.setValue("no-cache", forHTTPHeaderField: "Pragma")
        return request
    }

    private func targetURL(_ path: String) throws -> URL {
        guard let target = URL(
            string: String(path.drop(while: { $0 == "/" })),
            relativeTo: baseURL
        )?.absoluteURL else {
            throw AtomicPrivateSettlementClientErrorV1.invalidBaseURL
        }
        return target
    }

    private static func strictObject(_ data: Data) throws -> [String: Any] {
        guard !data.isEmpty else { throw AtomicPrivateSettlementClientErrorV1.invalidResponse }
        do {
            try StrictJSONDuplicateKeyRejector.rejectDuplicateObjectKeys(
                in: data,
                integerKeys: [
                    "accepted_at_height", "authoritative_height", "version", "lifecycle_code",
                ],
                requireAllNumbersInteger: true
            )
            let object = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
            guard let fields = object as? [String: Any] else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
            return fields
        } catch let error as AtomicPrivateSettlementClientErrorV1 {
            throw error
        } catch {
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
    }

    private static func validateRouteShape(
        route: String,
        object: [String: Any],
        expectedIdentifier: AtomicPrivateSettlementIdentifierV1?,
        expectedIdentifierField: String?,
        expectedNetworkId: String,
        approvalContext: AuditApprovalRequestContextV1?
    ) throws {
        guard Set(object.keys) == responseFields(route) else {
            throw AtomicPrivateSettlementClientErrorV1.invalidResponse
        }
        if let expectedIdentifier, let expectedIdentifierField,
           object[expectedIdentifierField] as? String != expectedIdentifier.jsonLiteral {
            throw AtomicPrivateSettlementClientErrorV1.responseSubstitution
        }
        if route.hasSuffix("/bundles") {
            for field in ["bundle_id", "carrier_id"] {
                guard let literal = object[field] as? String,
                      let identifier = try? AtomicPrivateSettlementIdentifierV1(literal),
                      identifier.jsonLiteral == literal else {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
            }
            guard let height = object["accepted_at_height"] as? NSNumber,
                  CFGetTypeID(height) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(height),
                  StrictJSONNumber.uint64(from: height) != nil else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
        }
        if route.hasSuffix("/audit-capsule") {
            guard let expectedIdentifier,
                  let height = object["authoritative_height"] as? NSNumber,
                  CFGetTypeID(height) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(height),
                  let exact = StrictJSONNumber.uint64(from: height),
                  exact > 0 else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
            guard let attestation = object["responder_attestation"] as? [String: Any],
                  Set(attestation.keys) == ["body", "signature"],
                  let body = attestation["body"] as? [String: Any],
                  Set(body.keys) == [
                      "version", "network_id", "payload_digest", "view_digest",
                      "authority_digest", "lifecycle_code", "authoritative_height", "responder",
                  ],
                  let version = body["version"] as? NSNumber,
                  StrictJSONNumber.uint64(from: version) == 1,
                  let bodyHeight = body["authoritative_height"] as? NSNumber,
                  StrictJSONNumber.uint64(from: bodyHeight) == exact,
                  let lifecycleCode = body["lifecycle_code"] as? NSNumber,
                  let exactLifecycleCode = StrictJSONNumber.uint64(from: lifecycleCode),
                  let lifecycle = object["lifecycle"] as? [String: Any],
                  let lifecycleStatus = lifecycle["status"] as? String,
                  let expectedLifecycleCode = [
                      "collecting": UInt64(0), "audited": 1, "prepared": 2,
                      "commit_certified": 3, "finalized": 4, "aborted": 5, "expired": 6,
                  ][lifecycleStatus],
                  exactLifecycleCode == expectedLifecycleCode,
                  body["network_id"] as? String == expectedNetworkId,
                  body["payload_digest"] as? String == expectedIdentifier.jsonLiteral,
                  let responder = body["responder"] as? String,
                  Self.isCanonicalMemberSignature(
                      attestation["signature"],
                      responder: responder
                  ) else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
            for field in ["network_id", "payload_digest", "view_digest", "authority_digest"] {
                guard let literal = body[field] as? String,
                      let identifier = try? AtomicPrivateSettlementIdentifierV1(literal),
                      identifier.jsonLiteral == literal else {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
            }
        }
        if route.hasSuffix("/audit-approvals") {
            guard let expectedIdentifier, let approvalContext,
                  let height = object["authoritative_height"] as? NSNumber,
                  CFGetTypeID(height) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(height),
                  let exact = StrictJSONNumber.uint64(from: height),
                  exact > 0, exact <= approvalContext.expiryHeight,
                  let collectedNumber = object["collected"] as? NSNumber,
                  CFGetTypeID(collectedNumber) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(collectedNumber),
                  let collected = StrictJSONNumber.uint64(from: collectedNumber),
                  collected >= 1, collected <= 255,
                  let requiredNumber = object["required"] as? NSNumber,
                  CFGetTypeID(requiredNumber) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(requiredNumber),
                  let required = StrictJSONNumber.uint64(from: requiredNumber),
                  required >= 1, required <= 255,
                  collected <= required,
                  let legOrdinalNumber = object["leg_ordinal"] as? NSNumber,
                  CFGetTypeID(legOrdinalNumber) != CFBooleanGetTypeID(),
                  !CFNumberIsFloatType(legOrdinalNumber),
                  let legOrdinal = StrictJSONNumber.uint64(from: legOrdinalNumber),
                  legOrdinal < 255,
                  legOrdinal == approvalContext.legOrdinal,
                  let committeeAuthority = object["committee_authority"] as? [String: Any],
                  let authorityRoute = Self.settlementRoute(committeeAuthority["route"]),
                  authorityRoute == approvalContext.route,
                  let newlyRecorded = object["newly_recorded"] as? NSNumber,
                  CFGetTypeID(newlyRecorded) == CFBooleanGetTypeID(),
                  let attestation = object["responder_attestation"] as? [String: Any],
                  Set(attestation.keys) == ["body", "signature"],
                  let body = attestation["body"] as? [String: Any],
                  Set(body.keys) == [
                      "version", "network_id", "payload_digest", "approval_digest",
                      "acknowledgement_digest", "authority_digest", "lifecycle_code",
                      "authoritative_height", "responder",
                  ],
                  let version = body["version"] as? NSNumber,
                  StrictJSONNumber.uint64(from: version) == 1,
                  let bodyHeight = body["authoritative_height"] as? NSNumber,
                  StrictJSONNumber.uint64(from: bodyHeight) == exact,
                  body["network_id"] as? String == expectedNetworkId,
                  body["network_id"] as? String == approvalContext.networkId.literal,
                  body["payload_digest"] as? String == expectedIdentifier.jsonLiteral,
                  object["payload_digest"] as? String == expectedIdentifier.jsonLiteral,
                  body["authority_digest"] as? String == approvalContext.authorityDigest.jsonLiteral,
                  let lifecycleCode = body["lifecycle_code"] as? NSNumber,
                  let exactLifecycleCode = StrictJSONNumber.uint64(from: lifecycleCode),
                  let lifecycle = object["lifecycle"] as? [String: Any],
                  let lifecycleStatus = lifecycle["status"] as? String,
                  let expectedLifecycleCode = [
                      "collecting": UInt64(0), "audited": 1,
                  ][lifecycleStatus],
                  exactLifecycleCode == expectedLifecycleCode,
                  (collected < required ? lifecycleStatus == "collecting" : lifecycleStatus == "audited"),
                  let responder = body["responder"] as? String,
                  Self.isCanonicalMemberSignature(
                      attestation["signature"],
                      responder: responder
                  ) else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
            for field in [
                "network_id", "payload_digest", "approval_digest",
                "acknowledgement_digest", "authority_digest",
            ] {
                guard let literal = body[field] as? String,
                      let identifier = try? AtomicPrivateSettlementIdentifierV1(literal),
                      identifier.jsonLiteral == literal else {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
            }
            guard let bundleLiteral = object["bundle_id"] as? String,
                  let bundleIdentifier = try? AtomicPrivateSettlementIdentifierV1(bundleLiteral),
                  bundleIdentifier.jsonLiteral == bundleLiteral,
                  bundleIdentifier == approvalContext.bundleId else {
                throw AtomicPrivateSettlementClientErrorV1.invalidResponse
            }
        }
        if route.hasSuffix("/phase-certificates") {
            for field in ["prepare_certificate", "commit_certificate"] {
                let value = object[field]
                guard value is NSNull || value is [String: Any] else {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
            }
        }
        if route.hasSuffix("/receipt") {
            guard let expectedIdentifier,
                  let status = object["status"] as? String,
                  ["pending", "finalized", "aborted"].contains(status),
                  let value = object["value"] as? [String: Any] else {
                throw AtomicPrivateSettlementClientErrorV1.responseSubstitution
            }
            let receivedBundleId: String?
            if status == "finalized" {
                guard Set(value.keys) == [
                    "version", "manifest", "authority_catalog", "legs", "finalized_height",
                ], let manifest = value["manifest"] as? [String: Any] else {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
                receivedBundleId = manifest["bundle_id"] as? String
            } else {
                if status == "pending", Set(value.keys) != ["bundle_id"] {
                    throw AtomicPrivateSettlementClientErrorV1.invalidResponse
                }
                receivedBundleId = value["bundle_id"] as? String
            }
            guard receivedBundleId == expectedIdentifier.jsonLiteral else {
                throw AtomicPrivateSettlementClientErrorV1.responseSubstitution
            }
        } else if route.contains("/bundles/"),
                  let manifest = object["manifest"],
                  !(manifest is NSNull) {
            guard let expectedIdentifier,
                  let manifestObject = manifest as? [String: Any],
                  manifestObject["bundle_id"] as? String == expectedIdentifier.jsonLiteral else {
                throw AtomicPrivateSettlementClientErrorV1.responseSubstitution
            }
        }
    }

    /// Syntax preflight of one suite-tagged `PrivateSettlementMemberSignatureV1`:
    /// exact keys, a known committee suite, canonical standard base64 of exactly that
    /// suite's signature width, and a responder key of the same suite (a canonical
    /// BLS-Normal subgroup point, or a canonical ML-DSA-65 key literal).
    ///
    /// This is allocation-bounded only. The mandatory native verifier then reconstructs
    /// the typed Norito preimage and verifies the responder's BLS-Normal (with its
    /// roster PoP) or ML-DSA-65 signature before the client returns the response.
    private static func isCanonicalMemberSignature(_ value: Any?, responder: String) -> Bool {
        guard let object = value as? [String: Any],
              Set(object.keys) == ["suite", "signature"],
              let suite = object["suite"] as? String,
              let inner = object["signature"] as? [String: Any],
              Set(inner.keys) == ["bytes"],
              let encoded = inner["bytes"] as? String else {
            return false
        }
        let signatureBytes: Int
        let isResponderOfSuite: (String) -> Bool
        switch suite {
        case "bls_normal":
            signatureBytes = 96
            isResponderOfSuite = ToriiCanonicalWire.isCanonicalBlsNormalPeerId
        case "ml_dsa65":
            signatureBytes = 3_309
            isResponderOfSuite = ToriiCanonicalWire.isCanonicalMlDsa65PeerId
        default:
            return false
        }
        guard encoded.utf8.count == 4 * ((signatureBytes + 2) / 3),
              let decoded = Data(base64Encoded: encoded),
              decoded.count == signatureBytes,
              decoded.base64EncodedString() == encoded else {
            return false
        }
        return isResponderOfSuite(responder)
    }

    private struct SettlementRouteV1: Equatable {
        let dataspaceId: UInt64
        let laneId: UInt64
        let laneIncarnation: AtomicPrivateSettlementIdentifierV1
    }

    private struct AuditApprovalRequestContextV1 {
        let networkId: NetworkId
        let bundleId: AtomicPrivateSettlementIdentifierV1
        let legOrdinal: UInt64
        let route: SettlementRouteV1
        let authorityDigest: AtomicPrivateSettlementIdentifierV1
        let expiryHeight: UInt64
    }

    private static func settlementRoute(_ value: Any?) -> SettlementRouteV1? {
        guard let route = value as? [String: Any],
              Set(route.keys) == ["dataspace_id", "lane_id", "lane_incarnation"],
              let dataspaceNumber = route["dataspace_id"] as? NSNumber,
              let dataspaceId = StrictJSONNumber.uint64(from: dataspaceNumber),
              let laneNumber = route["lane_id"] as? NSNumber,
              let laneId = StrictJSONNumber.uint64(from: laneNumber),
              laneId <= UInt64(UInt32.max),
              let incarnationLiteral = route["lane_incarnation"] as? String,
              let laneIncarnation = try? AtomicPrivateSettlementIdentifierV1(incarnationLiteral),
              laneIncarnation.jsonLiteral == incarnationLiteral else {
            return nil
        }
        return SettlementRouteV1(
            dataspaceId: dataspaceId,
            laneId: laneId,
            laneIncarnation: laneIncarnation
        )
    }

    private static func auditApprovalRequestContext(
        _ data: Data
    ) throws -> AuditApprovalRequestContextV1 {
        let request = try strictObject(data)
        guard Set(request.keys) == ["audit_policy", "approval"],
              request["audit_policy"] is [String: Any],
              let approval = request["approval"] as? [String: Any],
              Set(approval.keys) == ["body", "signature"],
              !(approval["signature"] is NSNull),
              let body = approval["body"] as? [String: Any],
              Set(body.keys) == [
                  "version", "network_id", "bundle_id", "leg_ordinal", "route",
                  "auditor_id", "audit_policy_digest", "audit_key_epoch", "statement_digest",
                  "proof_digest", "capsule_digest", "delta_digest", "anchor_root",
                  "authority_digest", "authority_context_height", "expiry_height",
              ],
              let version = body["version"] as? NSNumber,
              StrictJSONNumber.uint64(from: version) == 1,
              let networkLiteral = body["network_id"] as? String,
              let networkId = try? NetworkId(literal: networkLiteral),
              networkId.literal == networkLiteral,
              let bundleLiteral = body["bundle_id"] as? String,
              let bundleId = try? AtomicPrivateSettlementIdentifierV1(bundleLiteral),
              bundleId.jsonLiteral == bundleLiteral,
              let legOrdinalNumber = body["leg_ordinal"] as? NSNumber,
              let legOrdinal = StrictJSONNumber.uint64(from: legOrdinalNumber),
              legOrdinal < 255,
              let route = settlementRoute(body["route"]),
              let authorityLiteral = body["authority_digest"] as? String,
              let authorityDigest = try? AtomicPrivateSettlementIdentifierV1(authorityLiteral),
              authorityDigest.jsonLiteral == authorityLiteral,
              let authorityHeightNumber = body["authority_context_height"] as? NSNumber,
              let authorityContextHeight = StrictJSONNumber.uint64(from: authorityHeightNumber),
              authorityContextHeight > 0,
              let expiryNumber = body["expiry_height"] as? NSNumber,
              let expiryHeight = StrictJSONNumber.uint64(from: expiryNumber),
              expiryHeight > 0 else {
            throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
        }
        for field in [
            "audit_policy_digest", "statement_digest", "proof_digest", "capsule_digest",
            "delta_digest",
        ] {
            guard let literal = body[field] as? String,
                  let digest = try? AtomicPrivateSettlementIdentifierV1(literal),
                  digest.jsonLiteral == literal else {
                throw AtomicPrivateSettlementClientErrorV1.invalidPreparedRequest
            }
        }
        return AuditApprovalRequestContextV1(
            networkId: networkId,
            bundleId: bundleId,
            legOrdinal: legOrdinal,
            route: route,
            authorityDigest: authorityDigest,
            expiryHeight: expiryHeight
        )
    }

    private static func responseFields(_ route: String) -> Set<String> {
        if route.hasSuffix("/availability-shares") {
            return ["bundle_id", "payload_digest", "leg_ordinal", "disposition", "share"]
        }
        if route.hasSuffix("/prepare-votes") || route.hasSuffix("/commit-votes") {
            return ["bundle_id", "payload_digest", "leg_ordinal", "vote"]
        }
        if route.hasSuffix("/phase-certificates") {
            return [
                "bundle_id", "payload_digest", "leg_ordinal", "lifecycle",
                "prepare_certificate", "commit_certificate",
            ]
        }
        if route.hasSuffix("/certificates") {
            return ["bundle_id", "payload_digest", "leg_ordinal", "phase", "lifecycle"]
        }
        if route.hasSuffix("/legs") {
            return ["bundle_id", "payload_digest", "leg_ordinal", "disposition", "lifecycle"]
        }
        if route.hasSuffix("/audit-approvals") {
            return [
                "authoritative_height", "bundle_id", "payload_digest", "leg_ordinal",
                "committee_authority", "collected", "required", "newly_recorded",
                "lifecycle", "responder_attestation",
            ]
        }
        if route.hasSuffix("/bundles") {
            return ["bundle_id", "accepted_at_height", "carrier_id"]
        }
        if route.hasSuffix("/status") {
            return [
                "bundle_id", "payload_digest", "leg_ordinal", "route", "stored_at_height",
                "lifecycle_height", "expiry_height", "lifecycle",
            ]
        }
        if route.hasSuffix("/retained-proof") {
            return [
                "authoritative_height", "manifest", "audit_policy", "committee_authority",
                "statement", "proof", "delta", "audit_capsule_digest", "availability",
            ]
        }
        if route.hasSuffix("/retained-capsule") {
            return [
                "authoritative_height", "manifest", "audit_policy", "access_audit_policy",
                "committee_authority", "statement", "delta", "audit_capsule", "availability",
            ]
        }
        if route.hasSuffix("/committee-proof") {
            return [
                "manifest", "audit_policy", "committee_authority", "statement", "proof",
                "delta", "audit_approvals", "audit_capsule_digest", "availability", "lifecycle",
            ]
        }
        if route.hasSuffix("/audit-capsule") {
            return [
                "authoritative_height",
                "manifest", "audit_policy", "access_audit_policy", "committee_authority", "statement", "delta",
                "audit_capsule", "availability", "lifecycle", "responder_attestation",
            ]
        }
        if route.hasSuffix("/receipt") { return ["status", "value"] }
        if route.contains("/bundles/") {
            return ["manifest", "lifecycle", "finalized_height"]
        }
        return []
    }

    private static let forbiddenDefaultHeaders: Set<String> = [
        "authorization", "x-api-token", "x-iroha-witness", "x-iroha-account",
        "x-iroha-signature", "x-iroha-timestamp-ms", "x-iroha-nonce", "x-iroha-public-key",
        "x-iroha-operator-public-key", "x-iroha-operator-timestamp-ms",
        "x-iroha-operator-nonce", "x-iroha-operator-signature", "accept",
        "accept-encoding", "content-type", "content-length", "cache-control", "pragma", "host",
    ]
}
