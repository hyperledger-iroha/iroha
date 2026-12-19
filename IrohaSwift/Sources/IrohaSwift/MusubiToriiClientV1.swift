import Foundation

private final class MusubiV1RejectRedirectDelegate: NSObject, URLSessionTaskDelegate,
    @unchecked Sendable
{
    static let shared = MusubiV1RejectRedirectDelegate()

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

/// Exact-network authenticated client for the twelve typed Musubi first-release queries.
public final class MusubiToriiClientV1: @unchecked Sendable {
    public static let exactPackagePath = "/v1/musubi/queries/exact-package"
    public static let exactReleasePath = "/v1/musubi/queries/exact-release"
    public static let providerBundleAttestationPath =
        "/v1/musubi/queries/provider-bundle-attestation"
    public static let resolverIndexPath = "/v1/musubi/queries/resolver-index"
    public static let versionsPath = "/v1/musubi/queries/versions"
    public static let maintainersPath = "/v1/musubi/queries/maintainers"
    public static let archiveLocationsPath = "/v1/musubi/queries/archive-locations"
    public static let archiveRetentionPath = "/v1/musubi/queries/archive-retention"
    public static let aliasPath = "/v1/musubi/queries/alias"
    public static let aliasHistoryPath = "/v1/musubi/queries/alias-history"
    public static let orderedPrefixPath = "/v1/musubi/queries/ordered-prefix"
    public static let searchPath = "/v1/musubi/queries/search"

    private static let requestMaximumBytes = 64 * 1024
    private static let errorResponseMaximumBytes = 4 * 1024
    private static let responseInitialCapacity = 64 * 1024
    // Exact-release JSON repeats the bounded dependency vector in both registry projections.
    static let responseMaximumBytes = 32 * 1024 * 1024

    public let baseURL: URL
    public let defaultHeaders: [String: String]
    public let localSigningContext: ToriiLocalSigningContext
    private let session: URLSession
    private let canonicalRequestFreshness: ToriiCanonicalRequestFreshness

    public init(
        baseURL: URL,
        localSigningContext: ToriiLocalSigningContext,
        session: URLSession = .shared,
        defaultHeaders: [String: String] = [:],
        canonicalRequestFreshness: ToriiCanonicalRequestFreshness = .system
    ) {
        self.baseURL = baseURL.hasDirectoryPath ? baseURL : baseURL.appendingPathComponent("")
        self.localSigningContext = localSigningContext
        self.session = session
        self.defaultHeaders = defaultHeaders
        self.canonicalRequestFreshness = canonicalRequestFreshness
    }

    /// Fetches one exact structural package record.
    public func findExactPackage(
        _ request: MusubiExactPackageQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiPackageRecordV1 {
        let record: MusubiPackageRecordV1 = try await post(
            Self.exactPackagePath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try record.requireMatches(request)
        return record
    }

    /// Fetches paired home and universal projections for one exact release at finality.
    public func findExactRelease(
        _ request: MusubiExactReleaseQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiExactReleaseSnapshotV1 {
        let snapshot: MusubiExactReleaseSnapshotV1 = try await post(
            Self.exactReleasePath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try snapshot.requireMatches(request)
        return snapshot
    }

    /// Fetches one immutable provider proof by its archive/order/provider identity.
    public func findProviderBundleAttestation(
        _ request: MusubiProviderBundleAttestationKeyV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiProviderBundleAttestationRecordV1 {
        let record: MusubiProviderBundleAttestationRecordV1 = try await post(
            Self.providerBundleAttestationPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try record.requireMatches(request)
        return record
    }

    /// Reads the finalized universal sparse resolver index.
    public func findResolverIndex(
        _ request: MusubiResolverIndexQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiResolverIndexPageV1 {
        let page: MusubiResolverIndexPageV1 = try await post(
            Self.resolverIndexPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Lists exact structured versions for a package.
    public func findVersions(
        _ request: MusubiPackagePageQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiPageV1<MusubiVersionV1> {
        let page: MusubiPageV1<MusubiVersionV1> = try await post(
            Self.versionsPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Lists accepted owners/maintainers and pending invitations for a package.
    public func findMaintainers(
        _ request: MusubiPackagePageQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiPageV1<MusubiMaintainerDirectoryEntryV1> {
        let page: MusubiPageV1<MusubiMaintainerDirectoryEntryV1> = try await post(
            Self.maintainersPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Lists renewable SoraFS locations for an archive.
    public func findArchiveLocations(
        _ request: MusubiArchiveLocationQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiArchiveLocationPageV1 {
        let page: MusubiArchiveLocationPageV1 = try await post(
            Self.archiveLocationsPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Classifies a bounded exact archive batch for fail-closed cache retention.
    public func findArchiveRetention(
        _ request: MusubiArchiveRetentionQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiArchiveRetentionPageV1 {
        let page: MusubiArchiveRetentionPageV1 = try await post(
            Self.archiveRetentionPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Resolves one paid permanent global alias.
    public func findAlias(
        _ request: MusubiAliasQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiAliasRecordV1 {
        let record: MusubiAliasRecordV1 = try await post(
            Self.aliasPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try record.requireMatches(request)
        return record
    }

    /// Lists immutable history for one permanent global alias.
    public func findAliasHistory(
        _ request: MusubiAliasQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiPageV1<MusubiAliasHistoryEntryV1> {
        let page: MusubiPageV1<MusubiAliasHistoryEntryV1> = try await post(
            Self.aliasHistoryPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Scans the deterministic public package directory by byte prefix.
    public func findOrderedPrefix(
        _ request: MusubiOrderedPrefixQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiOrderedPrefixPageV1 {
        let page: MusubiOrderedPrefixPageV1 = try await post(
            Self.orderedPrefixPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    /// Searches the rebuildable finalized-event package metadata projection.
    public func search(
        _ request: MusubiSearchQueryV1,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> MusubiSearchPageV1 {
        let page: MusubiSearchPageV1 = try await post(
            Self.searchPath,
            request: request,
            canonicalAuth: canonicalAuth
        )
        try page.requireMatches(request)
        return page
    }

    private func post<Request: Encodable, Response: Decodable>(
        _ path: String,
        request payload: Request,
        canonicalAuth: ToriiCanonicalRequestAuth
    ) async throws -> Response {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let body: Data
        do {
            body = try encoder.encode(payload)
        } catch {
            throw ToriiClientError.invalidPayload(
                "Failed to encode strict Musubi V1 request: \(error.localizedDescription)"
            )
        }
        guard body.count <= Self.requestMaximumBytes else {
            throw ToriiClientError.invalidPayload(
                "Musubi request exceeds the \(Self.requestMaximumBytes)-byte route limit."
            )
        }
        guard let target = URL(string: String(path.dropFirst()), relativeTo: baseURL)?.absoluteURL else {
            throw ToriiClientError.invalidURL(path)
        }
        var request = URLRequest(url: target, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = "POST"
        request.httpBody = body
        let reserved = Set(
            [
                ToriiCanonicalRequest.headerAccount,
                ToriiCanonicalRequest.headerSignature,
                ToriiCanonicalRequest.headerTimestampMs,
                ToriiCanonicalRequest.headerNonce,
                ToriiCanonicalRequest.headerPublicKey,
                "X-Iroha-Witness",
            ].map { $0.lowercased() })
        guard defaultHeaders.keys.allSatisfy({ !reserved.contains($0.lowercased()) }) else {
            throw ToriiClientError.invalidPayload(
                "Canonical request headers must be supplied only through canonicalAuth."
            )
        }
        for (name, value) in defaultHeaders { request.setValue(value, forHTTPHeaderField: name) }
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        let timestampMs = canonicalRequestFreshness.timestampMs()
        let nonce = canonicalRequestFreshness.nonce()
        let authHeaders = try ToriiCanonicalRequest.buildHeaders(
            method: "POST",
            url: target,
            body: body,
            accountId: canonicalAuth.accountId,
            privateKey: canonicalAuth.privateKey,
            networkId: localSigningContext.networkId,
            timestampMs: timestampMs,
            nonce: nonce
        )
        for (name, value) in authHeaders {
            request.setValue(value, forHTTPHeaderField: name)
        }

        if let violation = IrohaTransportSecurity.httpViolation(
            context: "MusubiToriiClientV1",
            baseURL: baseURL,
            targetURL: target,
            headers: request.allHTTPHeaderFields ?? [:],
            body: body
        ) {
            throw ToriiClientError.invalidPayload(violation)
        }

        let bytes: URLSession.AsyncBytes
        let response: URLResponse
        do {
            (bytes, response) = try await session.bytes(
                for: request,
                delegate: MusubiV1RejectRedirectDelegate.shared
            )
        } catch {
            if error is CancellationError { throw CancellationError() }
            throw ToriiClientError.transport(error)
        }
        guard let http = response as? HTTPURLResponse else {
            bytes.task.cancel()
            throw ToriiClientError.invalidResponse
        }
        guard (200..<300).contains(http.statusCode) else {
            let data: Data
            do {
                data = try await Self.collectResponsePrefix(
                    bytes,
                    maximumBytes: Self.errorResponseMaximumBytes,
                    cancel: { bytes.task.cancel() }
                )
            } catch {
                bytes.task.cancel()
                if error is CancellationError { throw CancellationError() }
                throw ToriiClientError.transport(error)
            }
            throw ToriiClientError.api(
                ToriiAPIError.parse(
                    status: http.statusCode,
                    body: data,
                    rejectCode: http.value(forHTTPHeaderField: "x-iroha-reject-code")
                ) {
                    String(data: data.prefix(4 * 1024), encoding: .utf8)
                        ?? HTTPURLResponse.localizedString(forStatusCode: http.statusCode)
                }
            )
        }
        let data: Data
        do {
            data = try await Self.collectBoundedResponseBody(
                bytes,
                response: http,
                maximumBytes: Self.responseMaximumBytes,
                cancel: { bytes.task.cancel() }
            )
        } catch let error as ToriiClientError {
            throw error
        } catch {
            bytes.task.cancel()
            if error is CancellationError { throw CancellationError() }
            throw ToriiClientError.transport(error)
        }
        guard let contentType = http.value(forHTTPHeaderField: "Content-Type")?
            .split(separator: ";", maxSplits: 1).first?
            .trimmingCharacters(in: .whitespacesAndNewlines),
            contentType.caseInsensitiveCompare("application/json") == .orderedSame else {
            throw ToriiClientError.invalidPayload("Musubi response must use application/json.")
        }
        do {
            return try JSONDecoder().decode(Response.self, from: data)
        } catch {
            throw ToriiClientError.decoding(error)
        }
    }

    static func collectBoundedResponseBody<Bytes: AsyncSequence>(
        _ bytes: Bytes,
        response: HTTPURLResponse,
        maximumBytes: Int,
        cancel: () -> Void
    ) async throws -> Data where Bytes.Element == UInt8 {
        precondition(maximumBytes > 0)
        let declaredLength: Int?
        do {
            declaredLength = try validatedContentLength(
                response,
                maximumBytes: maximumBytes
            )
        } catch {
            cancel()
            throw error
        }

        var data = Data()
        data.reserveCapacity(
            min(
                declaredLength ?? Self.responseInitialCapacity,
                Self.responseInitialCapacity,
                maximumBytes
            )
        )
        do {
            for try await byte in bytes {
                guard data.count < maximumBytes else {
                    cancel()
                    throw ToriiClientError.invalidPayload(
                        "Musubi response exceeds the \(maximumBytes)-byte client limit."
                    )
                }
                data.append(byte)
            }
        } catch {
            cancel()
            throw error
        }

        let contentEncoding = response.value(forHTTPHeaderField: "Content-Encoding")?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let hasIdentityRepresentation = contentEncoding == nil
            || contentEncoding?.isEmpty == true
            || contentEncoding == "identity"
        if hasIdentityRepresentation, let declaredLength, data.count != declaredLength {
            cancel()
            throw ToriiClientError.invalidPayload(
                "Musubi response length does not match its Content-Length header."
            )
        }
        return data
    }

    private static func collectResponsePrefix<Bytes: AsyncSequence>(
        _ bytes: Bytes,
        maximumBytes: Int,
        cancel: () -> Void
    ) async throws -> Data where Bytes.Element == UInt8 {
        precondition(maximumBytes > 0)
        var data = Data()
        data.reserveCapacity(maximumBytes)
        for try await byte in bytes {
            data.append(byte)
            if data.count == maximumBytes {
                cancel()
                break
            }
        }
        return data
    }

    private static func validatedContentLength(
        _ response: HTTPURLResponse,
        maximumBytes: Int
    ) throws -> Int? {
        guard let raw = response.value(forHTTPHeaderField: "Content-Length") else {
            return nil
        }
        let isCanonical = !raw.isEmpty
            && raw.utf8.allSatisfy { (48...57).contains($0) }
            && (raw == "0" || !raw.hasPrefix("0"))
        guard isCanonical, let value = UInt64(raw), value <= UInt64(Int.max) else {
            throw ToriiClientError.invalidPayload(
                "Musubi response has a malformed or noncanonical Content-Length header."
            )
        }
        guard value <= UInt64(maximumBytes) else {
            throw ToriiClientError.invalidPayload(
                "Musubi response declares more than the \(maximumBytes)-byte client limit."
            )
        }
        return Int(value)
    }
}
