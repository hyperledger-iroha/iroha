import Foundation
import XCTest
@testable import IrohaSwift

private final class AtomicPrivateSettlementStubURLProtocolV1: URLProtocol {
    static var handler: ((URLRequest) throws -> (HTTPURLResponse, Data))?
    static var lastRequest: URLRequest?
    static var dispatchCount = 0

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        Self.lastRequest = request
        Self.dispatchCount += 1
        do {
            guard let handler = Self.handler else { throw URLError(.badServerResponse) }
            let (response, body) = try handler(request)
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: body)
            client?.urlProtocolDidFinishLoading(self)
        } catch {
            client?.urlProtocol(self, didFailWithError: error)
        }
    }

    override func stopLoading() {}
}

private struct AtomicPrivateSettlementAcceptingVerifierV1:
    AtomicPrivateSettlementResponseVerifyingV1
{
    func requireAvailable() throws {}

    func requireRetainedReadsAvailable() throws { try requireAvailable() }

    func verifyRetainedRead(
        operation: AtomicPrivateSettlementOperationV1,
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {
        try verifyCommitteeProof(
            responseJSON: responseJSON,
            expectedNetworkID: expectedNetworkID,
            requestedPayloadDigest: requestedPayloadDigest
        )
    }

    func verifyCommitteeProof(
        responseJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {}

    func verifyAuditorCapsule(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {}

    func verifyAuditApproval(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {}
}

private struct AtomicPrivateSettlementRejectingVerifierV1:
    AtomicPrivateSettlementResponseVerifyingV1
{
    func requireAvailable() throws {}

    func requireRetainedReadsAvailable() throws { try requireAvailable() }

    func verifyRetainedRead(
        operation: AtomicPrivateSettlementOperationV1,
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {
        try verifyCommitteeProof(
            responseJSON: responseJSON,
            expectedNetworkID: expectedNetworkID,
            requestedPayloadDigest: requestedPayloadDigest
        )
    }

    func verifyCommitteeProof(
        responseJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {
        throw AtomicPrivateSettlementNativeVerifierErrorV1.nativeRejected(-507)
    }

    func verifyAuditorCapsule(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {
        throw AtomicPrivateSettlementNativeVerifierErrorV1.nativeRejected(-507)
    }

    func verifyAuditApproval(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {
        throw AtomicPrivateSettlementNativeVerifierErrorV1.nativeRejected(-507)
    }
}

private struct AtomicPrivateSettlementUnavailableVerifierV1:
    AtomicPrivateSettlementResponseVerifyingV1
{
    func requireAvailable() throws {
        throw AtomicPrivateSettlementNativeVerifierErrorV1.bridgeUnavailable
    }

    func requireRetainedReadsAvailable() throws { try requireAvailable() }

    func verifyRetainedRead(
        operation: AtomicPrivateSettlementOperationV1,
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {
        try verifyCommitteeProof(
            responseJSON: responseJSON,
            expectedNetworkID: expectedNetworkID,
            requestedPayloadDigest: requestedPayloadDigest
        )
    }

    func verifyCommitteeProof(
        responseJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data
    ) throws {
        XCTFail("unavailable verifier must fail before committee-proof verification")
    }

    func verifyAuditorCapsule(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {
        XCTFail("unavailable verifier must fail before capsule verification")
    }

    func verifyAuditApproval(
        responseJSON: Data,
        requestJSON: Data,
        expectedNetworkID: Data,
        requestedPayloadDigest: Data,
        auditorSigningKey: String
    ) throws {
        XCTFail("unavailable verifier must fail before approval verification")
    }
}

@available(iOS 15.0, macOS 12.0, *)
final class AtomicPrivateSettlementToriiClientV1Tests: XCTestCase {
    private let sponsorSeed = Data(repeating: 0x61, count: 32)

    override func tearDown() {
        AtomicPrivateSettlementStubURLProtocolV1.handler = nil
        AtomicPrivateSettlementStubURLProtocolV1.lastRequest = nil
        AtomicPrivateSettlementStubURLProtocolV1.dispatchCount = 0
        super.tearDown()
    }

    func testNativeResponseVerifierLinkageProbeResolvesAllRestrictedSymbols() throws {
        #if canImport(Darwin)
        try AtomicPrivateSettlementNativeResponseVerifierV1().requireAvailable()
        try AtomicPrivateSettlementNativeResponseVerifierV1().requireRetainedReadsAvailable()
        #else
        XCTAssertThrowsError(try AtomicPrivateSettlementNativeResponseVerifierV1().requireAvailable()) { error in
            XCTAssertEqual(error as? AtomicPrivateSettlementNativeVerifierErrorV1, .bridgeUnavailable)
        }
        #endif
    }

    func testSharedNoritoJSONFixturePinsEveryPreparedRouteAndShape() throws {
        let root = try fixture()
        let routes = try XCTUnwrap(root["request_routes"] as? [[String: Any]])
            + XCTUnwrap(root["retained_read_routes"] as? [[String: Any]])
        XCTAssertEqual(routes.count, AtomicPrivateSettlementOperationV1.allCases.count)
        for route in routes {
            let operation = try XCTUnwrap(
                AtomicPrivateSettlementOperationV1(
                    rawValue: try XCTUnwrap(route["operation"] as? String)
                )
            )
            XCTAssertEqual(operation.path, route["path"] as? String)
            XCTAssertEqual(operation.auth.rawValue, route["auth"] as? String)
            let fields = try XCTUnwrap(route["top_level_fields"] as? [String])
            let object = Dictionary(uniqueKeysWithValues: fields.map { ($0, [:] as [String: Any]) })
            let request = try AtomicPrivateSettlementPreparedRequestV1(
                operation: operation,
                nativePreparedJSON: try JSONSerialization.data(
                    withJSONObject: object,
                    options: [.sortedKeys]
                )
            )
            XCTAssertEqual(request.operation, operation)
            XCTAssertTrue(request.description.contains("[REDACTED]"))
            request.close()
            XCTAssertThrowsError(try request.bytes())
        }
    }

    func testPreparedRequestRejectsDuplicateKeysAndOperationSubstitution() async throws {
        XCTAssertThrowsError(
            try AtomicPrivateSettlementPreparedRequestV1(
                operation: .auditApproval,
                nativePreparedJSON: Data(#"{"approval":{},"approval":{}}"#.utf8)
            )
        )
        let request = try AtomicPrivateSettlementPreparedRequestV1(
            operation: .bundleSubmit,
            nativePreparedJSON: Data(#"{"transaction":{}}"#.utf8)
        )
        let client = try makeClient()
        let auth = try sponsorAuth()
        do {
            _ = try await client.uploadLeg(request, sponsorAuth: auth)
            XCTFail("operation substitution must fail before dispatch")
        } catch AtomicPrivateSettlementClientErrorV1.operationSubstitution {
            XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, 0)
        }
    }

    func testBundleAdmissionUsesSharedFixtureAndRejectsMalformedDTO() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let valid = try XCTUnwrap(responses["bundle_submit"] as? [String: Any])
        let request = try AtomicPrivateSettlementPreparedRequestV1(
            operation: .bundleSubmit,
            nativePreparedJSON: Data(#"{"transaction":{}}"#.utf8)
        )
        install(valid, statusCode: 202)

        let admitted = try await makeClient().submitBundle(
            request,
            sponsorAuth: try sponsorAuth()
        )

        let captured = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertEqual(captured.httpMethod, "POST")
        XCTAssertEqual(captured.url?.path, "/api/v1/nexus/private-settlements/bundles")
        XCTAssertEqual(
            try XCTUnwrap(
                JSONSerialization.jsonObject(with: admitted.bytes()) as? NSDictionary
            ),
            valid as NSDictionary
        )
        XCTAssertNil(valid["lifecycle"])

        let canonical = try JSONSerialization.data(withJSONObject: valid, options: [.sortedKeys])
        let canonicalText = try XCTUnwrap(String(data: canonical, encoding: .utf8))
        let maximumHeight = canonicalText.replacingOccurrences(
            of: #""accepted_at_height":105"#,
            with: #""accepted_at_height":18446744073709551615"#
        )
        installRaw(Data(maximumHeight.utf8), statusCode: 202)
        _ = try await makeClient().submitBundle(
            request,
            sponsorAuth: try sponsorAuth()
        )

        install(valid, statusCode: 200)
        do {
            _ = try await makeClient().submitBundle(
                request,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("carrier admission must require HTTP 202")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        var malformed: [[String: Any]] = []
        let carrierLiteral = try XCTUnwrap(valid["carrier_id"] as? String)
        for (field, value) in [
            ("bundle_id", ids["bundle_hex"] as Any),
            ("carrier_id", carrierLiteral.lowercased() as Any),
            ("bundle_id", 1 as Any),
            ("carrier_id", NSNull() as Any),
            ("accepted_at_height", true as Any),
            ("accepted_at_height", -1 as Any),
            ("accepted_at_height", "105" as Any),
        ] {
            var candidate = valid
            candidate[field] = value
            malformed.append(candidate)
        }
        var invalidChecksum = valid
        let payloadLiteral = try XCTUnwrap(ids["payload_json"] as? String)
        invalidChecksum["carrier_id"] = String(payloadLiteral.dropLast()) + "0"
        malformed.append(invalidChecksum)
        var missing = valid
        missing.removeValue(forKey: "carrier_id")
        malformed.append(missing)
        var leaked = valid
        leaked["lifecycle"] = ["status": "finalized", "value": NSNull()]
        malformed.append(leaked)

        for candidate in malformed {
            install(candidate, statusCode: 202)
            do {
                _ = try await makeClient().submitBundle(
                    request,
                    sponsorAuth: try sponsorAuth()
                )
                XCTFail("malformed carrier admission DTO must fail closed")
            } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
        }

        let floatingHeight = canonicalText.replacingOccurrences(
            of: #""accepted_at_height":105"#,
            with: #""accepted_at_height":105.0"#
        )
        installRaw(Data(floatingHeight.utf8), statusCode: 202)
        do {
            _ = try await makeClient().submitBundle(
                request,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("floating-point height must fail closed")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        let negativeZero = canonicalText
            .replacingOccurrences(of: #""accepted_at_height":105"#, with: #""accepted_at_height":-0"#)
        installRaw(Data(negativeZero.utf8), statusCode: 202)
        do {
            _ = try await makeClient().submitBundle(
                request,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("negative-zero height must fail closed")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        let overflowHeight = maximumHeight.replacingOccurrences(
            of: "18446744073709551615",
            with: "18446744073709551616"
        )
        installRaw(Data(overflowHeight.utf8), statusCode: 202)
        do {
            _ = try await makeClient().submitBundle(
                request,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("overflowed height must fail closed")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
    }

    func testSponsorLegStatusIsNetworkBoundAndResponseStaysRedacted() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let response = try XCTUnwrap(responses["leg_status"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        install(response)

        let received = try await makeClient().getLegStatus(
            payloadDigest: payload,
            sponsorAuth: try sponsorAuth()
        )

        let request = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertEqual(
            request.url?.path,
            "/api/v1/nexus/private-settlements/legs/\(payload.pathComponent)/status"
        )
        XCTAssertEqual(request.httpMethod, "GET")
        XCTAssertNotNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))
        XCTAssertNil(request.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
        XCTAssertTrue(received.description.contains("[REDACTED]"))
        XCTAssertFalse(received.description.contains(try XCTUnwrap(ids["payload_json"] as? String)))
    }

    func testSponsorPhaseCertificateRecoveryIsBoundAndStrictlyAllowlisted() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let phaseCertificates = try XCTUnwrap(responses["phase_certificates"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        install(phaseCertificates)

        let received = try await makeClient().getPhaseCertificates(
            payloadDigest: payload,
            sponsorAuth: try sponsorAuth()
        )

        let request = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertEqual(
            request.url?.path,
            "/api/v1/nexus/private-settlements/legs/\(payload.pathComponent)/phase-certificates"
        )
        XCTAssertEqual(request.httpMethod, "GET")
        XCTAssertNil(request.httpBody)
        XCTAssertNotNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))
        XCTAssertNil(request.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
        XCTAssertTrue(received.description.contains("[REDACTED]"))

        var missingCertificate = phaseCertificates
        missingCertificate.removeValue(forKey: "commit_certificate")
        install(missingCertificate)
        do {
            _ = try await makeClient().getPhaseCertificates(
                payloadDigest: payload,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("both certificate fields must be explicit")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        var nonObjectCertificate = phaseCertificates
        nonObjectCertificate["prepare_certificate"] = []
        install(nonObjectCertificate)
        do {
            _ = try await makeClient().getPhaseCertificates(
                payloadDigest: payload,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("certificate values must be null or opaque objects")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        var leakedField = phaseCertificates
        leakedField["plaintext"] = "LEAK_CANARY"
        install(leakedField)
        do {
            _ = try await makeClient().getPhaseCertificates(
                payloadDigest: payload,
                sponsorAuth: try sponsorAuth()
            )
            XCTFail("route-specific allowlist must reject extra fields")
        } catch {
            XCTAssertFalse(String(describing: error).contains("LEAK_CANARY"))
        }
    }

    func testAuditorApprovalUsesSeparateRoleIdentityHeaders() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        install(try XCTUnwrap(responses["audit_approval"] as? [String: Any]))
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let request = try auditApprovalRequest(root)
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x72, count: 32))
        )

        let response = try await makeClient().submitAuditApproval(
            payloadDigest: payload,
            request: request,
            auditorSigningContext: role
        )

        XCTAssertFalse(try response.bytes().isEmpty)
        XCTAssertTrue(response.description.contains("[REDACTED]"))
        response.close()
        XCTAssertThrowsError(try response.bytes())

        let captured = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertEqual(
            captured.url?.path,
            "/api/v1/nexus/private-settlements/legs/\(payload.pathComponent)/audit-approvals"
        )
        XCTAssertNotNil(captured.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
        XCTAssertNil(captured.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))
    }

    func testRestrictedResponsesFailClosedWhenNativeVerifierRejects() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x7A, count: 32))
        )
        let verifier = AtomicPrivateSettlementRejectingVerifierV1()

        install(try XCTUnwrap(responses["auditor_capsule"] as? [String: Any]))
        do {
            _ = try await makeClient(responseVerifier: verifier).getAuditorCapsule(
                payloadDigest: payload,
                request: try auditorCapsuleRequest(root),
                auditorSigningContext: role
            )
            XCTFail("native capsule rejection must fail closed")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        install(try XCTUnwrap(responses["audit_approval"] as? [String: Any]))
        do {
            _ = try await makeClient(responseVerifier: verifier).submitAuditApproval(
                payloadDigest: payload,
                request: try auditApprovalRequest(root),
                auditorSigningContext: role
            )
            XCTFail("native approval rejection must fail closed")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
    }

    func testRetainedReadsSignTheirExactRequestAndRequireTypedVerification() async throws {
        let vectors = try XCTUnwrap(fixture()["retained_vectors"] as? [String: Any])
        let network = try NetworkId(bytes: AtomicPrivateSettlementIdentifierV1(
            XCTUnwrap(vectors["network_hex"] as? String)
        ).bytes)
        let payload = try AtomicPrivateSettlementIdentifierV1(XCTUnwrap(vectors["payload_hex"] as? String))
        let role = try ToriiOperatorSigningContext(
            networkId: network,
            signingKey: .ed25519(privateKey: Data(repeating: 0x7B, count: 32))
        )
        for (kind, operation): (String, AtomicPrivateSettlementOperationV1) in [
            ("proof", .retainedProof), ("capsule", .retainedCapsule),
        ] {
            let requestBytes = try JSONSerialization.data(
                withJSONObject: XCTUnwrap(vectors[kind + "_request"]), options: [.prettyPrinted, .sortedKeys]
            )
            let request = try AtomicPrivateSettlementPreparedRequestV1(
                operation: operation, nativePreparedJSON: requestBytes
            )
            let fetch = { (client: AtomicPrivateSettlementToriiClientV1, digest: AtomicPrivateSettlementIdentifierV1) async throws in
                if operation == .retainedProof {
                    return try await client.getRetainedProof(
                        payloadDigest: digest, request: request, validatorSigningContext: role
                    )
                }
                return try await client.getRetainedCapsule(
                    payloadDigest: digest, request: request, auditorSigningContext: role
                )
            }
            let prior = AtomicPrivateSettlementStubURLProtocolV1.dispatchCount
            do {
                _ = try await fetch(makeClient(network: network, responseVerifier: AtomicPrivateSettlementUnavailableVerifierV1()), payload)
                XCTFail("missing verifier reached retained route")
            } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
            XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, prior)

            let object = try XCTUnwrap(vectors[kind + "_response"] as? [String: Any])
            install(object)
            let client = try makeClient(network: network, responseVerifier: AtomicPrivateSettlementNativeResponseVerifierV1())
            let received = try await fetch(client, payload)
            let captured = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
            XCTAssertEqual(captured.httpMethod, "POST")
            XCTAssertEqual(
                captured.url?.path,
                "/api" + operation.path.replacingOccurrences(of: "{payload_digest}", with: payload.pathComponent)
            )
            XCTAssertEqual(try requestBody(captured), requestBytes)
            XCTAssertNotNil(captured.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
            XCTAssertTrue(received.description.contains("[REDACTED]"))
            var other = payload.bytes
            other[0] ^= 1
            do {
                _ = try await fetch(client, AtomicPrivateSettlementIdentifierV1(bytes: other))
                XCTFail("response from another leg reached the caller")
            } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

            if operation == .retainedProof {
                let encoded = try XCTUnwrap(object["proof"] as? String)
                let proof = try XCTUnwrap(Data(base64Encoded: encoded))
                XCTAssertTrue(encoded.hasSuffix("=") && proof.base64EncodedString() == encoded)
                // Keep the signed bytes intact and vary only their JSON representation.
                let alternatives: [Any] = [Array(proof), String(encoded.dropLast())]
                for alternative in alternatives {
                    var substituted = object
                    substituted["proof"] = alternative
                    install(substituted)
                    do {
                        _ = try await fetch(client, payload)
                        XCTFail("noncanonical retained proof reached the caller")
                    } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
                }
            }
        }
    }

    func testRestrictedRoutesRequireNativeVerifierBeforeHTTPDispatch() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x7B, count: 32))
        )
        let client = try makeClient(
            responseVerifier: AtomicPrivateSettlementUnavailableVerifierV1()
        )

        let restrictedCalls: [() async throws -> AtomicPrivateSettlementJSONResponseV1] = [
            { try await client.getCommitteeProof(
                payloadDigest: payload,
                validatorSigningContext: role
            ) },
            { try await client.getAuditorCapsule(
                payloadDigest: payload,
                request: try self.auditorCapsuleRequest(root),
                auditorSigningContext: role
            ) },
            { try await client.submitAuditApproval(
                payloadDigest: payload,
                request: try self.auditApprovalRequest(root),
                auditorSigningContext: role
            ) },
        ]
        for restrictedCall in restrictedCalls {
            do {
                _ = try await restrictedCall()
                XCTFail("restricted route must fail when the native verifier is unavailable")
            } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}
            XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, 0)
        }

        install(try XCTUnwrap(responses["bundle_status_aborted"] as? [String: Any]))
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        _ = try await client.getBundleStatus(bundleId: bundle)
        XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, 1)
    }

    func testAuditorCapsuleRequiresExactNonzeroAuthoritativeHeight() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let valid = try XCTUnwrap(responses["auditor_capsule"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x73, count: 32))
        )

        install(valid)
        _ = try await makeClient().getAuditorCapsule(
            payloadDigest: payload,
            request: try auditorCapsuleRequest(root),
            auditorSigningContext: role
        )
        let captured = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertEqual(
            captured.url?.path,
            "/api/v1/nexus/private-settlements/legs/\(payload.pathComponent)/audit-capsule"
        )
        XCTAssertNotNil(captured.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
        XCTAssertEqual(captured.httpMethod, "POST")
        XCTAssertEqual(
            try requestBody(captured),
            try auditorCapsuleRequest(root).bytes()
        )

        for invalidHeight: Any in [0, -1, 105.5, "105"] {
            var invalid = valid
            invalid["authoritative_height"] = invalidHeight
            install(invalid)
            do {
                _ = try await makeClient().getAuditorCapsule(
                    payloadDigest: payload,
                    request: try auditorCapsuleRequest(root),
                    auditorSigningContext: role
                )
                XCTFail("invalid authoritative height must fail closed")
            } catch {
                XCTAssertEqual(
                    error as? AtomicPrivateSettlementClientErrorV1,
                    .invalidResponse
                )
            }
        }

        let validData = try JSONSerialization.data(withJSONObject: valid, options: [.sortedKeys])
        let validText = try XCTUnwrap(String(data: validData, encoding: .utf8))
        let overflow = validText.replacingOccurrences(
            of: "\"authoritative_height\":105",
            with: "\"authoritative_height\":18446744073709551616"
        )
        installRaw(Data(overflow.utf8), statusCode: 200)
        do {
            _ = try await makeClient().getAuditorCapsule(
                payloadDigest: payload,
                request: try auditorCapsuleRequest(root),
                auditorSigningContext: role
            )
            XCTFail("overflow authoritative height must fail closed")
        } catch {
            XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidResponse)
        }
    }

    func testRestrictedAttestationsRejectSubstitutionMalformedShapeAndEncoding() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x74, count: 32))
        )
        let capsule = try XCTUnwrap(responses["auditor_capsule"] as? [String: Any])

        var invalidCapsules: [[String: Any]] = []
        invalidCapsules.append(
            changingAttestationBody(capsule) {
                $0["network_id"] = ids["payload_json"]
            }
        )
        invalidCapsules.append(
            changingAttestationBody(capsule) {
                $0["payload_digest"] = ids["bundle_json"]
            }
        )
        invalidCapsules.append(
            changingAttestationBody(capsule) {
                $0["responder"] = ""
            }
        )
        invalidCapsules.append(contentsOf: try malformedMemberSignatureCandidates(capsule))
        for invalid in invalidCapsules {
            install(invalid)
            do {
                _ = try await makeClient().getAuditorCapsule(
                    payloadDigest: payload,
                    request: try auditorCapsuleRequest(root),
                    auditorSigningContext: role
                )
                XCTFail("substituted or malformed capsule attestation must fail closed")
            } catch {
                XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidResponse)
            }
        }

        let approval = try XCTUnwrap(responses["audit_approval"] as? [String: Any])
        var invalidApprovals: [[String: Any]] = []
        invalidApprovals.append(
            changingAttestationBody(approval) {
                $0["network_id"] = ids["payload_json"]
            }
        )
        invalidApprovals.append(
            changingAttestationBody(approval) {
                $0["payload_digest"] = ids["bundle_json"]
            }
        )
        var wrongBundle = approval
        wrongBundle["bundle_id"] = ids["payload_json"]
        invalidApprovals.append(wrongBundle)
        var wrongOrdinal = approval
        wrongOrdinal["leg_ordinal"] = 1
        invalidApprovals.append(wrongOrdinal)
        var expired = approval
        expired["authoritative_height"] = 201
        if var attestation = expired["responder_attestation"] as? [String: Any],
           var body = attestation["body"] as? [String: Any] {
            body["authoritative_height"] = 201
            attestation["body"] = body
            expired["responder_attestation"] = attestation
        }
        invalidApprovals.append(expired)
        var wrongDataspace = approval
        if var authority = wrongDataspace["committee_authority"] as? [String: Any],
           var route = authority["route"] as? [String: Any] {
            route["dataspace_id"] = 8
            authority["route"] = route
            wrongDataspace["committee_authority"] = authority
        }
        invalidApprovals.append(wrongDataspace)
        let routeSubstitutions: [(String, Any)] = [
            ("lane_id", 4),
            ("lane_incarnation", try XCTUnwrap(ids["bundle_json"] as? String)),
        ]
        for (field, replacement) in routeSubstitutions {
            var wrongRoute = approval
            if var authority = wrongRoute["committee_authority"] as? [String: Any],
               var route = authority["route"] as? [String: Any] {
                route[field] = replacement
                authority["route"] = route
                wrongRoute["committee_authority"] = authority
            }
            invalidApprovals.append(wrongRoute)
        }
        invalidApprovals.append(
            changingAttestationBody(approval) {
                $0["authority_digest"] = ids["bundle_json"]
            }
        )
        var invalidCounts = approval
        invalidCounts["collected"] = 2
        invalidApprovals.append(invalidCounts)
        var invalidRequired = approval
        invalidRequired["required"] = 0
        invalidApprovals.append(invalidRequired)
        var invalidBoolean = approval
        invalidBoolean["newly_recorded"] = 1
        invalidApprovals.append(invalidBoolean)
        var invalidLifecycle = approval
        invalidLifecycle["lifecycle"] = ["status": "collecting", "value": NSNull()]
        invalidApprovals.append(invalidLifecycle)
        invalidApprovals.append(
            changingAttestationBody(approval) {
                $0["responder"] = ""
            }
        )
        invalidApprovals.append(contentsOf: try malformedMemberSignatureCandidates(approval))

        for invalid in invalidApprovals {
            install(invalid)
            do {
                _ = try await makeClient().submitAuditApproval(
                    payloadDigest: payload,
                    request: try auditApprovalRequest(root),
                    auditorSigningContext: role
                )
                XCTFail("substituted or malformed approval acknowledgement must fail closed")
            } catch {
                XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidResponse)
            }
        }

        let wrongNetworkRole = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.other,
            signingKey: .ed25519(privateKey: Data(repeating: 0x75, count: 32))
        )
        XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, invalidCapsules.count + invalidApprovals.count)
        do {
            _ = try await makeClient().getAuditorCapsule(
                payloadDigest: payload,
                request: try auditorCapsuleRequest(root),
                auditorSigningContext: wrongNetworkRole
            )
            XCTFail("a role identity from another network must fail before dispatch")
        } catch {
            XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidPreparedRequest)
        }
        XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, invalidCapsules.count + invalidApprovals.count)

        do {
            _ = try await makeClient().submitAuditApproval(
                payloadDigest: payload,
                request: try auditApprovalRequest(root, networkId: TestNetworkIds.other),
                auditorSigningContext: role
            )
            XCTFail("an approval prepared for another network must fail before dispatch")
        } catch {
            XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidPreparedRequest)
        }
        XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, invalidCapsules.count + invalidApprovals.count)

        install(
            try XCTUnwrap(responses["bundle_status_aborted"] as? [String: Any]),
            headers: ["Content-Type": "application/json", "Content-Encoding": "gzip"]
        )
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        do {
            _ = try await makeClient().getBundleStatus(bundleId: bundle)
            XCTFail("non-identity response encoding must fail closed")
        } catch {
            XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .invalidResponse)
        }

        XCTAssertThrowsError(
            try AtomicPrivateSettlementPreparedRequestV1(
                operation: .auditApproval,
                nativePreparedJSON: Data(#"{"approval":{"fractional":1e0}}"#.utf8)
            )
        )
    }

    func testRestrictedAttestationsAdmitMlDsa65MemberSignatureFromMlDsa65Responder() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let payload = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["payload_hex"] as? String)
        )
        let role = try ToriiOperatorSigningContext(
            networkId: TestNetworkIds.canonical,
            signingKey: .ed25519(privateKey: Data(repeating: 0x76, count: 32))
        )
        let signature = memberSignature("ml_dsa65", length: 3_309)
        XCTAssertEqual(
            ((signature["signature"] as? [String: Any])?["bytes"] as? String)?.count,
            4_412
        )
        XCTAssertTrue(ToriiCanonicalWire.isCanonicalMlDsa65PeerId(mlDsa65Responder()))
        XCTAssertFalse(ToriiCanonicalWire.isCanonicalMlDsa65PeerId(mlDsa65Responder(fill: 0)))
        let capsule = try XCTUnwrap(responses["auditor_capsule"] as? [String: Any])
        let approval = try XCTUnwrap(responses["audit_approval"] as? [String: Any])
        for responder in [mlDsa65Responder(), mlDsa65Responder(prefix: "")] {
            install(withResponder(capsule, responder: responder, signature: signature))
            _ = try await makeClient().getAuditorCapsule(
                payloadDigest: payload,
                request: try auditorCapsuleRequest(root),
                auditorSigningContext: role
            )
            install(withResponder(approval, responder: responder, signature: signature))
            _ = try await makeClient().submitAuditApproval(
                payloadDigest: payload,
                request: try auditApprovalRequest(root),
                auditorSigningContext: role
            )
        }
        XCTAssertEqual(AtomicPrivateSettlementStubURLProtocolV1.dispatchCount, 4)
    }

    func testPublicReceiptIsUnsignedAndSubstitutionFailsClosed() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        install(try XCTUnwrap(responses["receipt_pending"] as? [String: Any]))

        _ = try await makeClient().getBundleReceipt(bundleId: bundle)
        let request = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
        XCTAssertNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))
        XCTAssertNil(request.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))

        install(
            try XCTUnwrap(responses["receipt_pending"] as? [String: Any]),
            statusCode: 201
        )
        do {
            _ = try await makeClient().getBundleReceipt(bundleId: bundle)
            XCTFail("public receipt must require HTTP 200")
        } catch AtomicPrivateSettlementClientErrorV1.invalidResponse {}

        var substituted = try XCTUnwrap(responses["receipt_pending"] as? [String: Any])
        var value = try XCTUnwrap(substituted["value"] as? [String: Any])
        value["bundle_id"] = ids["payload_json"]
        substituted["value"] = value
        install(substituted)
        do {
            _ = try await makeClient().getBundleReceipt(bundleId: bundle)
            XCTFail("substituted receipt must fail")
        } catch AtomicPrivateSettlementClientErrorV1.responseSubstitution {}
    }

    func testPublicReceiptAcceptsExactPendingAndCanonicalTerminalIdentifiers() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        // Terminal fixtures check transport shape and identity, not certificate validity.
        for name in ["receipt_pending", "receipt_finalized", "receipt_aborted"] {
            let wire = try XCTUnwrap(responses[name] as? [String: Any])
            let encoded = try JSONSerialization.data(withJSONObject: wire, options: [.sortedKeys])
            installRaw(encoded, statusCode: 200)
            let actual = try await makeClient().getBundleReceipt(bundleId: bundle)
            XCTAssertEqual(try actual.bytes(), encoded)
            let request = try XCTUnwrap(AtomicPrivateSettlementStubURLProtocolV1.lastRequest)
            XCTAssertNil(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerSignature))
            XCTAssertNil(request.value(forHTTPHeaderField: "X-Iroha-Operator-Signature"))
            actual.close()
        }
    }

    func testPublicReceiptRejectsRemovedPendingLifecycleAndUnexpectedFields() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let bundleText = try XCTUnwrap(ids["bundle_json"] as? String)
        let bundle = try AtomicPrivateSettlementIdentifierV1(bundleText)
        var invalid: [[String: Any]] = [
            ["status": "pending", "value": ["bundle_id": bundleText, "memo": "RECEIPT_PRIVATE_CANARY"]],
            ["status": "pending", "value": [String: Any]()],
            ["status": "pending", "value": ["bundle_id": try XCTUnwrap(ids["payload_json"])]],
            ["status": "pending", "value": ["bundle_id": NSNull()]],
            ["status": "pending", "value": NSNull()],
            ["status": "pending", "value": [Any]()],
            ["status": "unknown", "value": ["bundle_id": bundleText]],
            ["status": "pending", "value": ["bundle_id": bundleText], "lifecycle": NSNull()],
        ]
        for status in ["collecting", "audited", "prepared", "commit_certified", "finalized", "aborted", "expired"] {
            invalid.append(["status": "pending", "value": [
                "bundle_id": bundleText, "lifecycle": ["status": status, "value": NSNull()],
            ]])
        }
        for wire in invalid {
            install(wire)
            do {
                _ = try await makeClient().getBundleReceipt(bundleId: bundle)
                XCTFail("malformed pending receipt must fail")
            } catch {
                XCTAssertNotNil(error as? AtomicPrivateSettlementClientErrorV1)
                XCTAssertFalse(String(describing: error).contains("RECEIPT_PRIVATE_CANARY"))
            }
        }
        let duplicate = "{\"status\":\"pending\",\"value\":{\"bundle_id\":\"RECEIPT_PRIVATE_CANARY\",\"bundle_id\":\"\(bundleText)\"}}"
        installRaw(Data(duplicate.utf8), statusCode: 200)
        do {
            _ = try await makeClient().getBundleReceipt(bundleId: bundle)
            XCTFail("duplicate pending identifier must fail")
        } catch {
            XCTAssertNotNil(error as? AtomicPrivateSettlementClientErrorV1)
            XCTAssertFalse(String(describing: error).contains("RECEIPT_PRIVATE_CANARY"))
        }
    }

    func testPublicReceiptFinalizedRejectsRootAliasesAndSubstitutedManifests() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let bundleText = try XCTUnwrap(ids["bundle_json"] as? String)
        let bundle = try AtomicPrivateSettlementIdentifierV1(bundleText)
        let finalized = try XCTUnwrap(responses["receipt_finalized"] as? [String: Any])
        let value = try XCTUnwrap(finalized["value"] as? [String: Any])
        var aliasOnly = value
        aliasOnly.removeValue(forKey: "manifest")
        aliasOnly["bundle_id"] = bundleText
        var withAlias = value
        withAlias["bundle_id"] = bundleText
        var invalidValues = [aliasOnly, withAlias]
        for manifest in [NSNull(), [Any](), [String: Any](),
                         ["bundle_id": try XCTUnwrap(ids["payload_json"])],
                         ["bundle_id": NSNull()]] as [Any] {
            var malformed = value
            malformed["manifest"] = manifest
            invalidValues.append(malformed)
        }
        var invalid = invalidValues.map { ["status": "finalized", "value": $0] as [String: Any] }
        var aborted = try XCTUnwrap(responses["receipt_aborted"] as? [String: Any])
        var abortValue = try XCTUnwrap(aborted["value"] as? [String: Any])
        abortValue["bundle_id"] = ids["payload_json"]
        aborted["value"] = abortValue
        invalid.append(aborted)
        for wire in invalid {
            install(wire)
            do {
                _ = try await makeClient().getBundleReceipt(bundleId: bundle)
                XCTFail("substituted or aliased terminal identifier must fail")
            } catch {
                XCTAssertNotNil(error as? AtomicPrivateSettlementClientErrorV1)
            }
        }
    }

    func testPublicReceiptKeeps404AndTransportErrorsDistinctFromPending() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        for code in ["not_found", "private_settlement_unavailable"] {
            install(try XCTUnwrap(responses["receipt_pending"] as? [String: Any]),
                    statusCode: 404,
                    headers: ["Content-Type": "application/json", "X-Iroha-Reject-Code": code])
            do {
                _ = try await makeClient().getBundleReceipt(bundleId: bundle)
                XCTFail("HTTP 404 must not become pending")
            } catch let error as AtomicPrivateSettlementClientErrorV1 {
                guard case let .httpStatus(status, _) = error else {
                    XCTFail("expected HTTP error, received \(error)")
                    continue
                }
                XCTAssertEqual(status, 404)
            }
        }
        AtomicPrivateSettlementStubURLProtocolV1.handler = { _ in
            throw URLError(.cannotConnectToHost)
        }
        do {
            _ = try await makeClient().getBundleReceipt(bundleId: bundle)
            XCTFail("transport failure must not become pending")
        } catch {
            XCTAssertEqual(error as? AtomicPrivateSettlementClientErrorV1, .transport)
        }
    }

    func testHTTPErrorDoesNotRenderCanaryBody() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        installHTTPError(rejectCode: "memo=LEAK_CANARY_987654")
        do {
            _ = try await makeClient().getBundleStatus(bundleId: bundle)
            XCTFail("HTTP 400 must fail")
        } catch {
            let rendered = String(describing: error)
            XCTAssertFalse(rendered.contains("LEAK_CANARY"))
            XCTAssertFalse(rendered.contains("987654"))
        }

        installHTTPError(rejectCode: "APS_POLICY_DENIED")
        do {
            _ = try await makeClient().getBundleStatus(bundleId: bundle)
            XCTFail("HTTP 400 must fail")
        } catch let error as AtomicPrivateSettlementClientErrorV1 {
            guard case let .httpStatus(code, rejectCode) = error else {
                XCTFail("HTTP 400 must remain a typed status error")
                return
            }
            XCTAssertEqual(code, 400)
            XCTAssertEqual(rejectCode, "APS_POLICY_DENIED")
        }

        installHTTPError(rejectCode: String(repeating: "A", count: 129))
        do {
            _ = try await makeClient().getBundleStatus(bundleId: bundle)
            XCTFail("HTTP 400 must fail")
        } catch let error as AtomicPrivateSettlementClientErrorV1 {
            guard case let .httpStatus(code, rejectCode) = error else {
                XCTFail("HTTP 400 must remain a typed status error")
                return
            }
            XCTAssertEqual(code, 400)
            XCTAssertNil(rejectCode)
        }
    }

    func testResponseURLSubstitutionFailsClosed() async throws {
        let root = try fixture()
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let status = try XCTUnwrap(responses["bundle_status_aborted"] as? [String: Any])
        let bundle = try AtomicPrivateSettlementIdentifierV1(
            try XCTUnwrap(ids["bundle_hex"] as? String)
        )
        AtomicPrivateSettlementStubURLProtocolV1.handler = { _ in
            let substitutedURL = try XCTUnwrap(URL(string: "https://collector.invalid/status"))
            let response = try XCTUnwrap(
                HTTPURLResponse(
                    url: substitutedURL,
                    statusCode: 200,
                    httpVersion: "HTTP/1.1",
                    headerFields: ["Content-Type": "application/json"]
                )
            )
            return (
                response,
                try JSONSerialization.data(withJSONObject: status, options: [.sortedKeys])
            )
        }

        do {
            _ = try await makeClient().getBundleStatus(bundleId: bundle)
            XCTFail("response URL substitution must fail")
        } catch AtomicPrivateSettlementClientErrorV1.responseSubstitution {}
    }

    private func makeClient(
        network: NetworkId = TestNetworkIds.canonical,
        responseVerifier: any AtomicPrivateSettlementResponseVerifyingV1 =
            AtomicPrivateSettlementAcceptingVerifierV1()
    ) throws -> AtomicPrivateSettlementToriiClientV1 {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [AtomicPrivateSettlementStubURLProtocolV1.self]
        return try AtomicPrivateSettlementToriiClientV1(
            baseURL: try XCTUnwrap(URL(string: "https://torii.example/api/")),
            localSigningContext: ToriiLocalSigningContext(networkId: network),
            session: URLSession(configuration: configuration),
            responseVerifier: responseVerifier
        )
    }

    private func sponsorAuth() throws -> ToriiCanonicalRequestAuth {
        ToriiCanonicalRequestAuth(
            accountId: try Keypair(privateKeyBytes: sponsorSeed)
                .accountId(networkPrefix: AccountId.defaultNetworkPrefix),
            privateKey: sponsorSeed
        )
    }

    private func install(
        _ object: [String: Any],
        statusCode: Int = 200,
        headers: [String: String] = ["Content-Type": "application/json"]
    ) {
        AtomicPrivateSettlementStubURLProtocolV1.handler = { request in
            let response = try XCTUnwrap(
                HTTPURLResponse(
                    url: try XCTUnwrap(request.url),
                    statusCode: statusCode,
                    httpVersion: "HTTP/1.1",
                    headerFields: headers
                )
            )
            return (
                response,
                try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
            )
        }
    }

    private func installRaw(_ data: Data, statusCode: Int) {
        AtomicPrivateSettlementStubURLProtocolV1.handler = { request in
            let response = try XCTUnwrap(
                HTTPURLResponse(
                    url: try XCTUnwrap(request.url),
                    statusCode: statusCode,
                    httpVersion: "HTTP/1.1",
                    headerFields: ["Content-Type": "application/json"]
                )
            )
            return (response, data)
        }
    }

    private func installHTTPError(rejectCode: String) {
        AtomicPrivateSettlementStubURLProtocolV1.handler = { request in
            let response = try XCTUnwrap(
                HTTPURLResponse(
                    url: try XCTUnwrap(request.url),
                    statusCode: 400,
                    httpVersion: "HTTP/1.1",
                    headerFields: [
                        "Content-Type": "text/plain",
                        "X-Iroha-Reject-Code": rejectCode,
                    ]
                )
            )
            return (response, Data("memo=LEAK_CANARY amount=987654".utf8))
        }
    }

    private func auditApprovalRequest(
        _ root: [String: Any],
        networkId: NetworkId = TestNetworkIds.canonical
    ) throws -> AtomicPrivateSettlementPreparedRequestV1 {
        let ids = try XCTUnwrap(root["identifiers"] as? [String: Any])
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let acknowledgement = try XCTUnwrap(responses["audit_approval"] as? [String: Any])
        let committeeAuthority = try XCTUnwrap(
            acknowledgement["committee_authority"] as? [String: Any]
        )
        let attestation = try XCTUnwrap(
            acknowledgement["responder_attestation"] as? [String: Any]
        )
        let attestationBody = try XCTUnwrap(attestation["body"] as? [String: Any])
        let body: [String: Any] = [
            "version": 1,
            "network_id": networkId.literal,
            "bundle_id": try XCTUnwrap(ids["bundle_json"] as? String),
            "leg_ordinal": 0,
            "route": try XCTUnwrap(committeeAuthority["route"] as? [String: Any]),
            "auditor_id": "auditor-test",
            "audit_policy_digest": try XCTUnwrap(ids["payload_json"] as? String),
            "audit_key_epoch": 1,
            "statement_digest": try XCTUnwrap(ids["payload_json"] as? String),
            "proof_digest": try XCTUnwrap(ids["payload_json"] as? String),
            "capsule_digest": try XCTUnwrap(ids["payload_json"] as? String),
            "delta_digest": try XCTUnwrap(ids["payload_json"] as? String),
            "anchor_root": String(repeating: "11", count: 32),
            "authority_digest": try XCTUnwrap(attestationBody["authority_digest"] as? String),
            "authority_context_height": 100,
            "expiry_height": 200,
        ]
        let capsule = try XCTUnwrap(responses["auditor_capsule"] as? [String: Any])
        let accessPolicy = try XCTUnwrap(capsule["access_audit_policy"] as? [String: Any])
        let object: [String: Any] = [
            "audit_policy": accessPolicy,
            "approval": ["body": body, "signature": "opaque-native-signature"],
        ]
        return try AtomicPrivateSettlementPreparedRequestV1(
            operation: .auditApproval,
            nativePreparedJSON: try JSONSerialization.data(
                withJSONObject: object,
                options: [.sortedKeys]
            )
        )
    }

    private func auditorCapsuleRequest(
        _ root: [String: Any]
    ) throws -> AtomicPrivateSettlementPreparedRequestV1 {
        let responses = try XCTUnwrap(root["responses"] as? [String: Any])
        let capsule = try XCTUnwrap(responses["auditor_capsule"] as? [String: Any])
        let accessPolicy = try XCTUnwrap(capsule["access_audit_policy"] as? [String: Any])
        return try AtomicPrivateSettlementPreparedRequestV1(
            operation: .auditorCapsule,
            nativePreparedJSON: try JSONSerialization.data(
                withJSONObject: ["audit_policy": accessPolicy],
                options: [.sortedKeys]
            )
        )
    }

    private func changingAttestationBody(
        _ object: [String: Any],
        _ change: (inout [String: Any]) -> Void
    ) -> [String: Any] {
        var candidate = object
        guard var attestation = candidate["responder_attestation"] as? [String: Any],
              var body = attestation["body"] as? [String: Any] else {
            return candidate
        }
        change(&body)
        attestation["body"] = body
        candidate["responder_attestation"] = attestation
        return candidate
    }

    private func changingAttestationSignature(
        _ object: [String: Any],
        to signature: Any
    ) -> [String: Any] {
        var candidate = object
        guard var attestation = candidate["responder_attestation"] as? [String: Any] else {
            return candidate
        }
        attestation["signature"] = signature
        candidate["responder_attestation"] = attestation
        return candidate
    }

    private func leb128Hex(_ value: Int) -> String {
        var remaining = value
        var bytes: [UInt8] = []
        repeat {
            let low = UInt8(remaining & 0x7f)
            remaining >>= 7
            bytes.append(remaining == 0 ? low : low | 0x80)
        } while remaining != 0
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// Canonical ML-DSA-65 PeerId: multicodec `0xee` and the payload length as lowercase
    /// LEB128 hex, then the 1952-byte key in uppercase hex.
    private func mlDsa65Responder(prefix: String = "ml-dsa:", fill: UInt8 = 0x5a) -> String {
        let payload = String(repeating: String(format: "%02X", fill), count: 1_952)
        return prefix + leb128Hex(0xee) + leb128Hex(1_952) + payload
    }

    private func taggedSignature(_ suite: Any, _ signature: Any) -> [String: Any] {
        ["suite": suite, "signature": signature]
    }

    private func memberSignature(_ suite: String, length: Int) -> [String: Any] {
        taggedSignature(
            suite,
            ["bytes": Data(repeating: 1, count: length).base64EncodedString()]
        )
    }

    private func withResponder(
        _ object: [String: Any],
        responder: String,
        signature: Any
    ) -> [String: Any] {
        changingAttestationSignature(
            changingAttestationBody(object) { $0["responder"] = responder },
            to: signature
        )
    }

    /// Suite-tagged signatures the syntax preflight refuses before native verification.
    private func malformedMemberSignatureCandidates(
        _ valid: [String: Any]
    ) throws -> [[String: Any]] {
        let attestation = try XCTUnwrap(valid["responder_attestation"] as? [String: Any])
        let body = try XCTUnwrap(attestation["body"] as? [String: Any])
        let blsResponder = try XCTUnwrap(body["responder"] as? String)
        let tagged = try XCTUnwrap(attestation["signature"] as? [String: Any])
        let blsBytes = try XCTUnwrap(
            (tagged["signature"] as? [String: Any])?["bytes"] as? String
        )
        let mlDsa = memberSignature("ml_dsa65", length: 3_309)
        let mlDsaBytes = try XCTUnwrap(
            (mlDsa["signature"] as? [String: Any])?["bytes"] as? String
        )
        let blsSignatures: [Any] = [
            // The bare base64 string used before suite tags.
            blsBytes,
            "AQ==",
            NSNull(),
            [Any](),
            taggedSignature("ml_dsa87", ["bytes": blsBytes]),
            taggedSignature("BLS_NORMAL", ["bytes": blsBytes]),
            taggedSignature(1, ["bytes": blsBytes]),
            ["suite": "bls_normal", "signature": ["bytes": blsBytes], "extra": 1] as [String: Any],
            ["suite": "bls_normal"],
            ["signature": ["bytes": blsBytes]],
            taggedSignature("bls_normal", ["bytes": blsBytes, "extra": 1] as [String: Any]),
            taggedSignature("bls_normal", [String: Any]()),
            taggedSignature("bls_normal", blsBytes),
            memberSignature("bls_normal", length: 95),
            memberSignature("bls_normal", length: 97),
            memberSignature("bls_normal", length: 3_309),
            // Non-canonical alphabets and spellings of 96 bytes.
            taggedSignature("bls_normal", ["bytes": String(blsBytes.dropLast()) + "-"]),
            taggedSignature("bls_normal", ["bytes": String(blsBytes.dropLast()) + "_"]),
            taggedSignature("bls_normal", ["bytes": " " + String(blsBytes.dropFirst())]),
            taggedSignature("bls_normal", ["bytes": String(blsBytes.dropLast(4)) + "AQE="]),
        ]
        let mlDsaSignatures: [Any] = [
            memberSignature("ml_dsa65", length: 3_308),
            memberSignature("ml_dsa65", length: 3_310),
            memberSignature("ml_dsa65", length: 96),
            taggedSignature("ml_dsa65", ["bytes": String(mlDsaBytes.dropLast()) + "_"]),
            taggedSignature("ml_dsa65", ["bytes": String(mlDsaBytes.dropLast(4)) + "AQE="]),
        ]
        var candidates = blsSignatures.map {
            withResponder(valid, responder: blsResponder, signature: $0)
        }
        candidates += mlDsaSignatures.map {
            withResponder(valid, responder: mlDsa65Responder(), signature: $0)
        }
        // The responder key must be in the signature's suite.
        candidates.append(withResponder(valid, responder: blsResponder, signature: mlDsa))
        candidates.append(
            withResponder(
                valid,
                responder: mlDsa65Responder(),
                signature: memberSignature("bls_normal", length: 96)
            )
        )
        for responder in [
            mlDsa65Responder(prefix: "ml-dsa-87:"),
            mlDsa65Responder(prefix: "bls_normal:"),
            mlDsa65Responder(fill: 0),
            mlDsa65Responder().lowercased(),
            String(mlDsa65Responder().dropLast(2)),
            " " + mlDsa65Responder(),
        ] {
            candidates.append(withResponder(valid, responder: responder, signature: mlDsa))
        }
        return candidates
    }

    private func requestBody(_ request: URLRequest) throws -> Data {
        if let body = request.httpBody { return body }
        let stream = try XCTUnwrap(request.httpBodyStream)
        stream.open()
        defer { stream.close() }
        var body = Data()
        var buffer = [UInt8](repeating: 0, count: 4_096)
        while true {
            let count = stream.read(&buffer, maxLength: buffer.count)
            if count < 0 { throw stream.streamError ?? URLError(.cannotDecodeContentData) }
            if count == 0 { return body }
            body.append(contentsOf: buffer.prefix(count))
        }
    }

    private func fixture() throws -> [String: Any] {
        var current = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        while current.path != "/" {
            let candidate = current.appendingPathComponent(
                "fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json"
            )
            if FileManager.default.fileExists(atPath: candidate.path) {
                return try XCTUnwrap(
                    JSONSerialization.jsonObject(with: Data(contentsOf: candidate))
                        as? [String: Any]
                )
            }
            current.deleteLastPathComponent()
        }
        throw NSError(
            domain: "AtomicPrivateSettlementToriiClientV1Tests",
            code: 1,
            userInfo: [
                NSLocalizedDescriptionKey:
                    "shared atomic-private-settlement fixture was not found"
            ]
        )
    }
}
