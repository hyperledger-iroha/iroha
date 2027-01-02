import Foundation
import CryptoKit
import XCTest
@testable import IrohaSwift

#if os(macOS)
private final class ToriiLoopbackHTTPSURLProtocol: URLProtocol {
    private let forwardingLock = NSLock()
    private var forwarding: (session: URLSession, task: URLSessionDataTask)?

    /// Delivering the reply makes the loading system call `stopLoading()` on another thread while the
    /// reply handler is still finishing. Only one of them may take the pair and end its session: two
    /// unsynchronized clears can release the session twice, and its task then crashes when it is freed.
    private func takeForwarding() -> (session: URLSession, task: URLSessionDataTask)? {
        forwardingLock.withLock {
            defer { forwarding = nil }
            return forwarding
        }
    }

    override class func canInit(with request: URLRequest) -> Bool {
        request.url?.scheme == "https"
            && ["127.0.0.1", "localhost", "::1"].contains(request.url?.host ?? "")
    }

    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        guard let url = request.url,
              var components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        else {
            client?.urlProtocol(self, didFailWithError: URLError(.badURL))
            return
        }
        components.scheme = "http"
        guard let forwardedURL = components.url else {
            client?.urlProtocol(self, didFailWithError: URLError(.badURL))
            return
        }
        var forwardedRequest = request
        forwardedRequest.url = forwardedURL
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = []
        let session = URLSession(configuration: configuration)
        let task = session.dataTask(with: forwardedRequest) { [weak self] data, response, error in
            guard let self else { return }
            defer { self.takeForwarding()?.session.finishTasksAndInvalidate() }
            if let error {
                self.client?.urlProtocol(self, didFailWithError: error)
                return
            }
            guard let response else {
                self.client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
                return
            }
            let deliveredResponse: URLResponse
            if let http = response as? HTTPURLResponse {
                var headers: [String: String] = [:]
                for (key, value) in http.allHeaderFields {
                    guard let key = key as? String else { continue }
                    headers[key] = String(describing: value)
                }
                deliveredResponse = HTTPURLResponse(
                    url: url,
                    statusCode: http.statusCode,
                    httpVersion: "HTTP/1.1",
                    headerFields: headers
                ) ?? response
            } else {
                deliveredResponse = response
            }
            self.client?.urlProtocol(
                self,
                didReceive: deliveredResponse,
                cacheStoragePolicy: .notAllowed
            )
            if let data { self.client?.urlProtocol(self, didLoad: data) }
            self.client?.urlProtocolDidFinishLoading(self)
        }
        forwardingLock.withLock { forwarding = (session, task) }
        task.resume()
    }

    override func stopLoading() {
        guard let forwarding = takeForwarding() else { return }
        forwarding.task.cancel()
        forwarding.session.invalidateAndCancel()
    }
}

final class ToriiClientIntegrationTests: XCTestCase {
    private var mock: ToriiMockProcess?
    private let signingSeed = Data(repeating: 0x41, count: 32)

    override func setUpWithError() throws {
        try super.setUpWithError()
        guard let server = ToriiMockProcess() else {
            try failRequiredNativeTestCapability(
                "python interpreter not available for Torii mock"
            )
        }
        mock = server
    }

    override func tearDown() {
        mock?.stop()
        mock = nil
        super.tearDown()
    }

    private func secureMockBaseURL(_ mock: ToriiMockProcess) throws -> URL {
        var components = try XCTUnwrap(
            URLComponents(url: mock.baseURL, resolvingAgainstBaseURL: false)
        )
        components.scheme = "https"
        return try XCTUnwrap(components.url)
    }

    private func secureMockSession() -> URLSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [ToriiLoopbackHTTPSURLProtocol.self]
        return URLSession(configuration: configuration)
    }

    private func makeAuthenticatedMockClient(_ mock: ToriiMockProcess) throws -> ToriiClient {
        let accountId = try Keypair(privateKeyBytes: signingSeed)
            .accountId(networkPrefix: AccountId.defaultNetworkPrefix)
        return ToriiClient(
            baseURL: try secureMockBaseURL(mock),
            session: secureMockSession(),
            localSigningContext: ToriiLocalSigningContext(networkId: TestNetworkIds.canonical),
            canonicalRequestAuth: ToriiCanonicalRequestAuth(
                accountId: accountId,
                privateKey: signingSeed
            )
        )
    }

    func testAttachmentLifecycleAgainstMock() throws {
        guard let mock else { return }
        let accountId = try Keypair(privateKeyBytes: signingSeed)
            .accountId(networkPrefix: AccountId.defaultNetworkPrefix)
        let canonicalAuth = ToriiCanonicalRequestAuth(
            accountId: accountId,
            privateKey: signingSeed
        )
        let client = try makeAuthenticatedMockClient(mock)
        let payload = Data("{\"hello\":\"swift\"}".utf8)

        var attachmentId: String?
        let uploadExpectation = expectation(description: "upload")
        client.uploadAttachment(data: payload, contentType: "application/json", canonicalAuth: canonicalAuth) { result in
            switch result {
            case .success(let meta):
                attachmentId = meta.id
            case .failure(let error):
                XCTFail("upload failed: \(error)")
            }
            uploadExpectation.fulfill()
        }
        wait(for: [uploadExpectation], timeout: 5)

        guard let id = attachmentId else {
            XCTFail("attachment id missing")
            return
        }

        let listExpectation = expectation(description: "list")
        client.listAttachments(canonicalAuth: canonicalAuth) { result in
            switch result {
            case .success(let metas):
                XCTAssertTrue(metas.contains(where: { $0.id == id }))
            case .failure(let error):
                XCTFail("list failed: \(error)")
            }
            listExpectation.fulfill()
        }
        wait(for: [listExpectation], timeout: 5)

        let getExpectation = expectation(description: "get")
        client.getAttachment(id: id, canonicalAuth: canonicalAuth) { result in
            switch result {
            case .success(let (data, contentType)):
                XCTAssertEqual(data, payload)
                XCTAssertEqual(contentType, "application/json")
            case .failure(let error):
                XCTFail("get failed: \(error)")
            }
            getExpectation.fulfill()
        }
        wait(for: [getExpectation], timeout: 5)

        let deleteExpectation = expectation(description: "delete")
        client.deleteAttachment(id: id, canonicalAuth: canonicalAuth) { result in
            if case let .failure(error) = result {
                XCTFail("delete failed: \(error)")
            }
            deleteExpectation.fulfill()
        }
        wait(for: [deleteExpectation], timeout: 5)

        let listAfterExpectation = expectation(description: "list after")
        client.listAttachments(canonicalAuth: canonicalAuth) { result in
            switch result {
            case .success(let metas):
                XCTAssertFalse(metas.contains(where: { $0.id == id }))
            case .failure(let error):
                XCTFail("list-after failed: \(error)")
            }
            listAfterExpectation.fulfill()
        }
        wait(for: [listAfterExpectation], timeout: 5)
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testPipelineSubmitAndWaitSuccessAgainstMock() async throws {
        let envelope = try tcMakePipelineEnvelope(marker: 0x11)
        let scenarioHash = envelope.transactionHash.hexEncodedString()
        try await preparePipelineScenario(.success,
                                          hashHex: scenarioHash,
                                          statusKinds: ["Queued", "Approved", "Committed", "Applied"])
        let mock = try XCTUnwrap(self.mock)
        let client = try makeAuthenticatedMockClient(mock)
        let sdk = IrohaSDK(toriiClient: client)
        sdk.pipelinePollOptions = PipelineStatusPollOptions(pollInterval: 0.01, timeout: 1)
        let status = try await sdk.submitAndWait(envelope: envelope)
        XCTAssertEqual(status.hash, scenarioHash)
        XCTAssertEqual(status.status.state, .applied)
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testPipelineSubmitAndWaitFailureAgainstMock() async throws {
        let envelope = try tcMakePipelineEnvelope(marker: 0x22)
        let scenarioHash = envelope.transactionHash.hexEncodedString()
        try await preparePipelineScenario(.failure, hashHex: scenarioHash)
        let mock = try XCTUnwrap(self.mock)
        let client = try makeAuthenticatedMockClient(mock)
        let sdk = IrohaSDK(toriiClient: client)
        sdk.pipelinePollOptions = PipelineStatusPollOptions(pollInterval: 0.01, timeout: 1)
        do {
            _ = try await sdk.submitAndWait(envelope: envelope)
            XCTFail("expected pipeline failure")
        } catch let error as PipelineStatusError {
            guard case let .failure(hash, status, payload) = error else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(hash, scenarioHash)
            XCTAssertEqual(status, "Rejected")
            XCTAssertEqual(payload.hash, scenarioHash)
            XCTAssertEqual(payload.status.kind, "Rejected")
        } catch {
            XCTFail("unexpected error: \(error)")
        }
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testPipelineSubmitAndWaitTimeoutAgainstMock() async throws {
        let envelope = try tcMakePipelineEnvelope(marker: 0x33)
        let scenarioHash = envelope.transactionHash.hexEncodedString()
        try await preparePipelineScenario(.timeout,
                                          hashHex: scenarioHash,
                                          statusKinds: ["Queued"],
                                          repeatLast: true)
        let mock = try XCTUnwrap(self.mock)
        let client = try makeAuthenticatedMockClient(mock)
        let sdk = IrohaSDK(toriiClient: client)
        sdk.pipelinePollOptions = PipelineStatusPollOptions(pollInterval: 0.01,
                                                            timeout: 0.3,
                                                            maxAttempts: 3)
        do {
            _ = try await sdk.submitAndWait(envelope: envelope)
            XCTFail("expected pipeline timeout")
        } catch let error as PipelineStatusError {
            guard case let .timeout(hash, attempts) = error else {
                return XCTFail("unexpected error: \(error)")
            }
            XCTAssertEqual(hash, scenarioHash)
            XCTAssertGreaterThanOrEqual(attempts, 3)
        } catch {
            XCTFail("unexpected error: \(error)")
        }
    }

    private enum PipelineScenario: String {
        case success
        case failure
        case timeout
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testGetDaManifestBundleDecodesResponse() async throws {
        let ticket = String(repeating: "a", count: 64)
        let manifestPayload = Data([0xDE, 0xAD, 0xBE, 0xEF])
        let manifestObject: [String: Any] = ["chunker_handle": "demo.profile@1.0.0"]
        let chunkPlanObject: [String: Any] = [
            "schema": "sorafs.chunk_fetch_plan.v1",
            "payload_digest_blake3_hex": String(repeating: "c", count: 64),
            "chunk_fetch_specs": [[
                "chunk_index": 0,
                "offset": 0,
                "length": 262_144,
                "digest_blake3": String(repeating: "22", count: 32)
            ]]
        ]
        var responseObject: [String: Any] = [
            "storage_ticket": ticket,
            "client_blob_id": String(repeating: "b", count: 64),
            "blob_hash": String(repeating: "c", count: 64),
            "manifest_hash": String(repeating: "e", count: 64),
            "chunk_root": String(repeating: "d", count: 64),
            "lane_id": 7,
            "epoch": 42,
            "manifest_len": manifestPayload.count,
            "manifest_norito": manifestPayload.base64EncodedString()
        ]
        responseObject["manifest"] = manifestObject
        responseObject["chunk_plan"] = chunkPlanObject

        StubURLProtocol.handler = { request in
            XCTAssertEqual(request.url?.path, "/v1/da/manifests/\(ticket)")
            let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: nil,
                                           headerFields: ["Content-Type": "application/json"])!
            let body = try JSONSerialization.data(withJSONObject: responseObject, options: [.sortedKeys])
            return (response, body)
        }

        let bundle = try await tcMakeClient().getDaManifestBundle(storageTicketHex: ticket.uppercased())
        XCTAssertEqual(bundle.storageTicketHex, ticket)
        XCTAssertEqual(bundle.clientBlobIdHex, String(repeating: "b", count: 64))
        XCTAssertEqual(bundle.blobHashHex, String(repeating: "c", count: 64))
        XCTAssertEqual(bundle.manifestBytes, manifestPayload)
        XCTAssertEqual(bundle.laneId, 7)
        XCTAssertEqual(bundle.epoch, 42)
        guard case let .object(manifestJSON)? = bundle.manifestJson else {
            return XCTFail("missing manifest details")
        }
        XCTAssertEqual(manifestJSON["chunker_handle"], ToriiJSONValue.string("demo.profile@1.0.0"))
        let planJSONString = try bundle.chunkPlanJSONString()
        let decodedPlan = try JSONSerialization.jsonObject(with: Data(planJSONString.utf8)) as? NSDictionary
        XCTAssertEqual(decodedPlan, chunkPlanObject as NSDictionary)
    }

    func testDaManifestBundleRejectsRetiredOrUnboundChunkPlans() throws {
        let chunkSpecs: [ToriiJSONValue] = [
            .object([
                "chunk_index": .number(0),
                "offset": .number(0),
                "length": .number(1),
                "digest_blake3": .string(String(repeating: "22", count: 32))
            ])
        ]
        let invalidPlans: [(String, ToriiJSONValue)] = [
            ("retired bare array", .array(chunkSpecs)),
            (
                "missing payload digest",
                .object([
                    "schema": .string("sorafs.chunk_fetch_plan.v1"),
                    "chunk_fetch_specs": .array(chunkSpecs)
                ])
            ),
            (
                "zero payload digest",
                .object([
                    "schema": .string("sorafs.chunk_fetch_plan.v1"),
                    "payload_digest_blake3_hex": .string(String(repeating: "00", count: 32)),
                    "chunk_fetch_specs": .array(chunkSpecs)
                ])
            ),
            (
                "substituted payload digest",
                .object([
                    "schema": .string("sorafs.chunk_fetch_plan.v1"),
                    "payload_digest_blake3_hex": .string(String(repeating: "11", count: 32)),
                    "chunk_fetch_specs": .array(chunkSpecs)
                ])
            )
        ]

        for (label, plan) in invalidPlans {
            var raw = tcMakeSampleManifestRaw()
            raw["chunk_plan"] = plan
            XCTAssertThrowsError(try ToriiDaManifestBundle(raw: raw), label)
        }
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testFetchDaPayloadViaGatewayUsesInjectedOrchestrator() async throws {
        let ticket = String(repeating: "e", count: 64)
        let manifestPayload = Data([0xAA, 0xBB, 0xCC])
        let manifestObject: [String: Any] = ["chunker_handle": "demo.chunker@2.1.0"]
        let chunkPlanObject: [String: Any] = [
            "schema": "sorafs.chunk_fetch_plan.v1",
            "payload_digest_blake3_hex": String(repeating: "2", count: 64),
            "chunk_fetch_specs": [[
                "chunk_index": 0,
                "offset": 0,
                "length": 1,
                "digest_blake3": String(repeating: "22", count: 32)
            ]]
        ]
        var responseObject: [String: Any] = [
            "storage_ticket": ticket,
            "client_blob_id": String(repeating: "1", count: 64),
            "blob_hash": String(repeating: "2", count: 64),
            "manifest_hash": String(repeating: "4", count: 64),
            "chunk_root": String(repeating: "3", count: 64),
            "lane_id": 3,
            "epoch": 9,
            "manifest_len": manifestPayload.count,
            "manifest_norito": manifestPayload.base64EncodedString()
        ]
        responseObject["manifest"] = manifestObject
        responseObject["chunk_plan"] = chunkPlanObject

        StubURLProtocol.handler = { request in
            XCTAssertEqual(request.url?.path, "/v1/da/manifests/\(ticket)")
            let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: nil,
                                           headerFields: ["Content-Type": "application/json"])!
            let body = try JSONSerialization.data(withJSONObject: responseObject, options: [.sortedKeys])
            return (response, body)
        }

        let provider = try SorafsGatewayProvider(
            name: "demo",
            providerIdHex: String(repeating: "f", count: 64),
            gatewayPublicKeyHex: String(repeating: "ab", count: 32),
            baseURL: URL(string: "https://gateway.test")!,
            streamTokenB64: Data("token".utf8).base64EncodedString()
        )
        let report = SorafsGatewayFetchReport(
            chunkCount: 1,
            providerReports: [],
            chunkReceipts: [],
            scoreboard: nil
        )
        let payload = Data("payload".utf8)
        let fetchResult = SorafsGatewayFetchResult(payload: payload, report: report, reportJSON: "{}")
        let orchestrator = StubGatewayFetcher(result: fetchResult)

        let result = try await tcMakeClient().fetchDaPayloadViaGateway(
            storageTicketHex: ticket,
            providers: [provider],
            orchestrator: orchestrator
        )
        XCTAssertEqual(result.manifest.storageTicketHex, ticket)
        XCTAssertEqual(result.chunkerHandle, "demo.chunker@2.1.0")
        XCTAssertEqual(result.gatewayResult.payload, payload)
        XCTAssertEqual(orchestrator.capturedProviders?.count, 1)
        let expectedPlanData = try JSONSerialization.data(withJSONObject: chunkPlanObject, options: [.sortedKeys])
        let expectedPlan = try JSONDecoder().decode(ToriiJSONValue.self, from: expectedPlanData)
        XCTAssertEqual(orchestrator.capturedPlan, expectedPlan)
    }

    func testGatewayFetchReportDecodesTelemetryRegion() throws {
        let json = #"""
        {
            "chunk_count": 1,
            "provider_reports": [],
            "chunk_receipts": [],
            "scoreboard": null,
            "telemetry_region": "iad-prod"
        }
        """#
        let report = try SorafsGatewayFetchReport.decode(from: json)
        XCTAssertEqual(report.telemetryRegion, "iad-prod")
    }

    @available(iOS 15.0, macOS 12.0, *)
    func testSubmitDaBlobPostsPayloadAndParsesReceipt() async throws {
        let digest = Data(repeating: 0xAB, count: 32)
        let privateKeyBytes = Data(repeating: 0x11, count: 32)
        let privateKey = try Curve25519.Signing.PrivateKey(rawRepresentation: privateKeyBytes)
        let owner = try AccountAddress.fromAccount(
            publicKey: privateKey.publicKey.rawRepresentation, algorithm: "ed25519"
        ).toI105(networkPrefix: AccountId.defaultNetworkPrefix)
        var submission = ToriiDaBlobSubmission(
            networkId: TestNetworkIds.canonical,
            owner: owner,
            payload: Data("payload".utf8),
            laneId: 9,
            epoch: 4,
            sequence: 2,
            metadata: [
                ToriiDaMetadataEntry(key: "da.stream", value: Data("demo".utf8))
            ],
            clientBlobId: digest,
            privateKeyHex: privateKeyBytes.upperHexString()
        )
        submission.codec = "application/octet-stream"

        let prepared = try ToriiDaIngestRequestBuilder(submission: submission).makeRequestBody()
        let authorizationDigest = try XCTUnwrap(Data(hexString: prepared.artifacts.signingDigestHex))
        var sidecar = submission
        sidecar.blobClass = .nexusLaneSidecar
        let sidecarPrepared = try ToriiDaIngestRequestBuilder(submission: sidecar).makeRequestBody()
        let sidecarDigest = try XCTUnwrap(Data(hexString: sidecarPrepared.artifacts.signingDigestHex))
        let blobDigest = try XCTUnwrap(Data(hexString: prepared.artifacts.payloadHashHex))
        var returnedOwner = owner
        var returnedStatus = "pending_pin_authorization"
        var returnedDuplicate = false
        StubURLProtocol.handler = { request in
            XCTAssertEqual(request.value(forHTTPHeaderField: ToriiCanonicalRequest.headerAccount), canonicalRequestAccountHeaderValue(owner))
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(request.url?.path, "/v1/da/ingest")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
            let body = tcBodyJSON(from: request)
            XCTAssertEqual(body["network_id"] as? String, TestNetworkIds.canonical.literal)
            XCTAssertEqual(body["owner"] as? String, owner)
            XCTAssertEqual(body["lane_id"] as? Int, 9)
            XCTAssertEqual(body["epoch"] as? Int, 4)
            XCTAssertEqual(body["sequence"] as? Int, 2)
            XCTAssertEqual(body["chunk_size"] as? Int, 262_144)
            XCTAssertEqual(body["codec"] as? [String], ["application/octet-stream"])
            if let clientTuple = body["client_blob_id"] as? [[NSNumber]],
               let first = clientTuple.first {
                XCTAssertEqual(first.count, 32)
                XCTAssertEqual(first.map { $0.intValue }, digest.map { Int($0) })
            } else {
                XCTFail("missing client blob id")
            }

            let digestArray = digest.map { NSNumber(value: Int($0)) }
            let blobClass = body["blob_class"] as? [String: Any]
            let scopeDigest = blobClass?["class"] as? String == "NexusLaneSidecar" ? sidecarDigest : authorizationDigest
            let responseTicket = (0..<32).map { _ in NSNumber(value: 0x31) }
            let receiptPayload: [String: Any] = [
                "client_blob_id": [digestArray],
                "lane_id": 9,
                "epoch": 4,
                "blob_hash": [Array(blobDigest)],
                "chunk_root": [digestArray],
                "manifest_hash": [digestArray],
                "storage_ticket": [responseTicket],
                "pdp_commitment": Data("commit".utf8).base64EncodedString(),
                "retention_policy": [
                    "hot_retention_secs": 3600, "cold_retention_secs": 172800, "required_replicas": 3,
                    "storage_class": ["type": "Hot", "value": NSNull()] as [String: Any],
                    "governance_tag": ["da.sidecar"]
                ] as [String: Any],
                "stripe_layout": [
                    "total_stripes": 1,
                    "shards_per_stripe": 14,
                    "row_parity_stripes": 0
                ],
                "queued_at_unix": 1_700_000_000,
                "operator_signature": "DEADBEEF",
                "rent_quote": [
                    "base_rent": "900",
                    "protocol_reserve": "180",
                    "provider_reward": "720",
                    "pdp_bonus": "45",
                    "potr_bonus": "30",
                    "egress_credit_per_gib": "3"
                ]
            ]
            let responseObject: [String: Any] = [
                "status": returnedStatus,
                "duplicate": returnedDuplicate,
                "receipt": receiptPayload,
                "pin_scope": ["network_id": TestNetworkIds.canonical.literal, "owner": returnedOwner,
                              "request_authorization_digest": [Array(scopeDigest)],
                              "lane_id": 9, "epoch": 4, "sequence": 2, "alias": NSNull(),
                              "storage_ticket": [responseTicket], "manifest_hash": [digestArray],
                              "commitment_digest": [digestArray]] as [String: Any]
            ]
            let response = HTTPURLResponse(
                url: request.url!,
                statusCode: 202,
                httpVersion: nil,
                headerFields: [
                    "Content-Type": "application/json",
                    ToriiPdpCommitmentHeader: "base64-header"
                ]
            )!
            let bodyData = try JSONSerialization.data(withJSONObject: responseObject, options: [.sortedKeys])
            return (response, bodyData)
        }

        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [StubURLProtocol.self]
        let client = ToriiClient(baseURL: URL(string: "https://example.test")!,
                                 session: URLSession(configuration: configuration),
                                 localSigningContext: ToriiLocalSigningContext(networkId: submission.networkId),
                                 canonicalRequestAuth: ToriiCanonicalRequestAuth(accountId: owner, privateKey: privateKeyBytes))
        let result = try await client.submitDaBlob(submission)
        XCTAssertEqual(result.status, "pending_pin_authorization")
        XCTAssertFalse(result.duplicate)
        XCTAssertEqual(result.artifacts.clientBlobIdHex, digest.upperHexString())
        XCTAssertEqual(result.artifacts.payloadLength, submission.payload.count)
        XCTAssertEqual(result.pdpCommitmentHeaderBase64, "base64-header")
        guard let receipt = result.receipt else {
            return XCTFail("missing receipt")
        }
        XCTAssertEqual(receipt.laneId, 9)
        XCTAssertEqual(receipt.epoch, 4)
        XCTAssertEqual(receipt.operatorSignatureHex, "DEADBEEF")
        XCTAssertEqual(receipt.retentionPolicy.requiredReplicas, 3)
        XCTAssertEqual(receipt.retentionPolicy.governanceTag, "da.sidecar")
        let rentQuote = receipt.rentQuote
        XCTAssertEqual(rentQuote.baseRent, "900")
        XCTAssertEqual(rentQuote.protocolReserve, "180")
        XCTAssertEqual(rentQuote.providerReward, "720")
        XCTAssertEqual(rentQuote.pdpBonus, "45")
        XCTAssertEqual(rentQuote.potrBonus, "30")
        XCTAssertEqual(rentQuote.egressCreditPerGib, "3")
        let currentPrefix = try AccountAddress.inspectI105NetworkPrefix(owner).chainDiscriminant
        returnedOwner = try AccountAddress.fromI105(owner).toI105(chainDiscriminant: currentPrefix == 369 ? 753 : 369)
        do {
            _ = try await client.submitDaBlob(submission)
            XCTFail("accepted a returned scope with a foreign I105 prefix")
        } catch ToriiClientError.invalidPayload(let reason) {
            XCTAssertTrue(reason.contains("signed request"))
        }
        returnedOwner = owner
        returnedStatus = "published"
        do {
            _ = try await client.submitDaBlob(submission)
            XCTFail("published Taikai without a scope witness")
        } catch ToriiClientError.invalidPayload(let reason) {
            XCTAssertTrue(reason.contains("acknowledgement status"))
        }
        returnedDuplicate = true
        let replay = try await client.submitDaBlob(submission)
        XCTAssertEqual(replay.status, "published")
        XCTAssertTrue(replay.duplicate)
        returnedDuplicate = false
        submission.pinScopeSignature = Data(repeating: 0x31, count: 64)
        let completed = try await client.submitDaBlob(submission)
        XCTAssertEqual(completed.status, "published")
        returnedOwner = try AccountAddress.fromI105(owner).toI105(chainDiscriminant: currentPrefix == 369 ? 753 : 369)
        do {
            _ = try await client.submitDaBlob(submission)
            XCTFail("published a pin with a mismatched owner")
        } catch ToriiClientError.invalidPayload(let reason) {
            XCTAssertTrue(reason.contains("signed request"))
        }
        returnedOwner = owner
        var authorizedSidecar = sidecar
        authorizedSidecar.pinScopeSignature = submission.pinScopeSignature
        do {
            _ = try await client.submitDaBlob(authorizedSidecar)
            XCTFail("reported Taikai publication for a sidecar")
        } catch ToriiClientError.invalidPayload(let reason) {
            XCTAssertTrue(reason.contains("acknowledgement status"))
        }
        returnedStatus = "accepted"
        for mismatched in [submission, sidecar] {
            do {
                _ = try await client.submitDaBlob(mismatched)
                XCTFail("accepted a Taikai segment or a first submission without a scope witness")
            } catch ToriiClientError.invalidPayload(let reason) {
                XCTAssertTrue(reason.contains("acknowledgement status"))
            }
        }
        let accepted = try await client.submitDaBlob(authorizedSidecar)
        XCTAssertEqual(accepted.status, "accepted")
        returnedDuplicate = true
        let sidecarReplay = try await client.submitDaBlob(sidecar)
        XCTAssertEqual(sidecarReplay.status, "accepted")
        XCTAssertTrue(sidecarReplay.duplicate)
        returnedStatus = "pending_pin_authorization"
        do {
            _ = try await client.submitDaBlob(submission)
            XCTFail("accepted a pending acknowledgement for an authorized pin")
        } catch ToriiClientError.invalidPayload(let reason) {
            XCTAssertTrue(reason.contains("acknowledgement status"))
        }
    }

    @available(iOS 15.0, macOS 12.0, *)
    private func preparePipelineScenario(_ scenario: PipelineScenario,
                                         hashHex: String,
                                         statusKinds: [String]? = nil,
                                         repeatLast: Bool? = nil) async throws {
        let mock = try XCTUnwrap(self.mock)
        try await mock.resetState()
        try await mock.configurePipeline(scenario: scenario.rawValue,
                                         hash: hashHex,
                                         statusKinds: statusKinds,
                                         repeatLast: repeatLast)
    }

    private func makeSampleManifestRaw(storageTicket: String = String(repeating: "aa", count: 32)) -> [String: ToriiJSONValue] {
        let manifestBytes = Data("sample-manifest".utf8).base64EncodedString()
        return [
            "storage_ticket": .string(storageTicket),
            "client_blob_id": .string(String(repeating: "bb", count: 32)),
            "blob_hash": .string(String(repeating: "cc", count: 32)),
            "manifest_hash": .string(String(repeating: "ff", count: 32)),
            "chunk_root": .string(String(repeating: "dd", count: 32)),
            "lane_id": .number(1),
            "epoch": .number(2),
            "manifest_len": .number(16),
            "manifest_norito": .string(manifestBytes),
            "manifest": .object([
                "chunking": .object([
                    "namespace": .string("sorafs"),
                    "name": .string("sf1"),
                    "semver": .string("1.0.0")
                ])
            ]),
            "chunk_plan": .object([
                "schema": .string("sorafs.chunk_fetch_plan.v1"),
                "payload_digest_blake3_hex": .string(String(repeating: "cc", count: 32)),
                "chunk_fetch_specs": .array([
                    .object([
                        "chunk_index": .number(0),
                        "offset": .number(0),
                        "length": .number(4),
                        "digest_blake3": .string(String(repeating: "ee", count: 32))
                    ])
                ])
            ])
        ]
    }

    private func makeSampleManifestBundle(storageTicket: String = String(repeating: "aa", count: 32)) throws -> ToriiDaManifestBundle {
        try ToriiDaManifestBundle(raw: makeSampleManifestRaw(storageTicket: storageTicket))
    }

    private func makeGatewayFetchResult() -> SorafsGatewayFetchResult {
        let report = SorafsGatewayFetchReport(
            chunkCount: 1,
            providerReports: [],
            chunkReceipts: [],
            scoreboard: nil
        )
        return SorafsGatewayFetchResult(
            payload: Data([0x01, 0x02]),
            report: report,
            reportJSON: #"{"chunk_count":1}"#
        )
    }

    private func loadDaProofFixture() throws -> (manifest: Data, payload: Data, blobHashHex: String) {
        let fixtureRoot = repositoryRootURL()
            .appendingPathComponent("fixtures/da/reconstruct/rs_parity_v1", isDirectory: true)
        let manifestHexURL = fixtureRoot.appendingPathComponent("manifest.norito.hex")
        let manifestJSONURL = fixtureRoot.appendingPathComponent("manifest.json")
        let payloadURL = fixtureRoot.appendingPathComponent("payload.bin")

        let manifestHex = try String(contentsOf: manifestHexURL, encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let manifestData = try XCTUnwrap(
            Data(hexString: manifestHex),
            "failed to decode DA manifest fixture"
        )
        let payloadData = try Data(contentsOf: payloadURL)
        let manifestJSONData = try Data(contentsOf: manifestJSONURL)
        let manifestObject = try XCTUnwrap(
            try JSONSerialization.jsonObject(with: manifestJSONData) as? [String: Any],
            "DA manifest fixture must be a JSON object"
        )
        let blobArray = try XCTUnwrap(
            manifestObject["blob_hash"] as? [[NSNumber]],
            "blob_hash fixture missing"
        )
        let blobBytes = try XCTUnwrap(blobArray.first, "blob_hash fixture is empty")
        let blobHex = blobBytes.reduce(into: "") { partialResult, value in
            partialResult.append(String(format: "%02x", value.uint8Value))
        }
        return (manifestData, payloadData, blobHex)
    }

    private func repositoryRootURL() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // ToriiClientTests.swift
            .deletingLastPathComponent() // IrohaSwiftTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // IrohaSwift
    }

    private func makeStubProofSummary() -> ToriiDaProofSummary {
        let proof = ToriiDaProofRecord(
            origin: "explicit",
            leafIndex: 0,
            chunkIndex: 0,
            segmentIndex: 0,
            leafOffset: 0,
            leafLength: 32,
            segmentOffset: 0,
            segmentLength: 32,
            chunkOffset: 0,
            chunkLength: 32,
            payloadLength: 32,
            chunkDigestHex: "aa",
            chunkRootHex: "bb",
            segmentDigestHex: "cc",
            leafDigestHex: "dd",
            leafBytes: Data(),
            segmentLeavesHex: [],
            chunkSegmentsHex: [],
            chunkCount: 1,
            chunkMerklePathHex: [],
            verified: true
        )
        return ToriiDaProofSummary(
            blobHashHex: "aa",
            chunkRootHex: "bb",
            porRootHex: "cc",
            leafCount: 1,
            segmentCount: 1,
            chunkCount: 1,
            sampleCount: 0,
            sampleSeed: 0,
            proofCount: 1,
            proofs: [proof]
        )
    }
}
#endif
