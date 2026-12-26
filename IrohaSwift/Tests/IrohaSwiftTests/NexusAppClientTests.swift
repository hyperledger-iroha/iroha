import Foundation
import CryptoKit
import XCTest
@testable import IrohaSwift

final class NexusAppClientTests: XCTestCase {
    private static let accountChainDiscriminant: UInt16 = 753
    private static let assetDefinitionID = "7EAD8EFYUx1aVKZPUU1fyKvr8dF1"
    private static let signingKey = try! Curve25519.Signing.PrivateKey(
        rawRepresentation: Data(repeating: 0x11, count: 32)
    )
    private static let publicKey = signingKey.publicKey.rawRepresentation
    private static let placeholderSignature = Data(repeating: 7, count: 64)
    private static let accountID = "soraQｺ6cﾌn8ﾋjagKｼヱﾄｸEﾒﾍCaｳ4ﾕiX9dﾆhiﾗcﾏn4CxKcnP7ﾋ8ﾚｻ9ｵtｿﾅｸYﾏtK1ｼEDA664"
    private static let destinationAccountID = "soraQｹｷMﾏﾁhｼｲnvｵﾐ8QhZeﾆｵ9ﾖuﾅYsNﾀﾙﾋP2TdScﾚqｽｻbｻｳﾂMpyvJｶﾉqﾃxyｷｺi45PLNQ5"

    func testApprovalPreservesMlDsaControllerAndKey() async throws {
        let pair = try MlDsaKeypair.generate(suite: .mlDsa65)
        let account = try AccountId.makeI105(publicKey: pair.publicKey,
                                             algorithm: "ml-dsa",
                                             networkPrefix: Self.accountChainDiscriminant)
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(accountID: account, signingPublicKey: pair.publicKey)
            )
        )
        let approved = try await client.awaitApproval(session: NexusConnectSession(
            sessionID: "wallet-session", walletLaunchURI: URL(string: "iroha://connect")!
        ))
        XCTAssertEqual(approved.session?.approvedAccount, account)
        XCTAssertEqual(approved.signingPublicKey, pair.publicKey)
    }

    func testTransferWithWalletBuildsSignsSubmitsAndWaits() async throws {
        let connect = FakeConnect()
        let torii = FakeToriiSubmitter()
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   appId: "sample-app",
                                   signingPublicKey: Self.publicKey),
            connectTransport: connect,
            toriiSubmitter: torii
        )

        let session = try await client.startConnect(
            options: NexusConnectOptions(walletURIBase: URL(string: "sora://wallet/connect")!)
        )
        let approved = try await client.awaitApproval(session: session)
        let approvedSession = try XCTUnwrap(approved.session)
        let receipt = try await client.transferWithWallet(
            session: approvedSession,
            input: sampleInput(),
            options: NexusFinalizeOptions(waitForFinalStatus: true)
        )

        XCTAssertEqual(approved.accountID, Self.accountID)
        XCTAssertEqual(receipt.finalStatus, "Applied")
        XCTAssertEqual(receipt.transactionHashHex, torii.submittedHash)
        XCTAssertEqual(receipt.transactionHashHex, receipt.signedTransaction.hashHex)
        XCTAssertEqual(receipt.signedTransaction.payload, connect.lastSignable?.payloadBytes)
        XCTAssertEqual(receipt.signedTransaction.signedTransaction.isEmpty, false)
        var payloadReader = CanonicalNoritoReader(data: try XCTUnwrap(receipt.signedTransaction.payload))
        for _ in 0..<9 { _ = try payloadReader.readCompactField() }
        XCTAssertEqual(payloadReader.remaining(), 0)
    }

    func testInvalidPollOptionsFailBeforeSigningOrSubmitting() async throws {
        let connect = FakeConnect()
        let torii = FakeToriiSubmitter()
        let client = makePollingClient(connect: connect, torii: torii)
        let session = try await client.startConnect()
        let draft = try client.buildTransferDraft(input: sampleInput())
        let signature = NexusWalletSignature(
            signature: try Self.signingKey.signature(for: IrohaHash.hash(draft.signable.payloadBytes)),
            algorithm: "ed25519"
        )
        for poll in [
            PipelineStatusPollOptions(pollInterval: -.infinity),
            PipelineStatusPollOptions(timeout: .nan),
            PipelineStatusPollOptions(maxAttempts: 0),
        ] {
            let options = NexusFinalizeOptions(pipelineStatusPollOptions: poll)
            let walletError = await expectNexusErrorAsync {
                _ = try await client.transferWithWallet(session: session, input: draft.input, options: options)
            }
            XCTAssertEqual(walletError.code, "status_wait_failed")
            XCTAssertEqual(walletError.submissionState, .notSubmitted)
            XCTAssertNil(connect.lastSignable)
            XCTAssertNil(torii.submittedHash)
            let submitError = await expectNexusErrorAsync {
                _ = try await client.finalizeAndSubmit(signable: draft.signable, signature: signature, options: options)
            }
            XCTAssertEqual(submitError.code, "status_wait_failed")
            XCTAssertEqual(submitError.submissionState, .notSubmitted)
            XCTAssertNil(torii.submittedHash)
        }
    }

    private func makePollingClient(connect: FakeConnect = FakeConnect(),
                                   torii: FakeToriiSubmitter = FakeToriiSubmitter()) -> NexusAppClient {
        NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID,
                                   signingPublicKey: Self.publicKey),
            connectTransport: connect,
            toriiSubmitter: torii
        )
    }

    func testZeroTimeoutAndUnusedPollingOptionsRemainValid() async throws {
        let client = makePollingClient()
        let session = try await client.startConnect()
        let waited = try await client.transferWithWallet(
            session: session, input: sampleInput(),
            options: NexusFinalizeOptions(pipelineStatusPollOptions: .init(pollInterval: 0, timeout: 0, maxAttempts: 1))
        )
        XCTAssertEqual(waited.finalStatus, "Applied")
        let submitted = try await client.transferWithWallet(
            session: session, input: sampleInput(),
            options: NexusFinalizeOptions(waitForFinalStatus: false, pipelineStatusPollOptions: .init(maxAttempts: 0))
        )
        XCTAssertNil(submitted.finalStatus)
    }

    func testLateAppliedFromDelegatedWaiterFails() async throws {
        let torii = FakeToriiSubmitter()
        torii.beforeReturningStatus = { try? await Task.sleep(nanoseconds: 15_000_000) }
        let client = makePollingClient(torii: torii)
        let session = try await client.startConnect()
        let error = await expectNexusErrorAsync {
            _ = try await client.transferWithWallet(
                session: session, input: sampleInput(),
                options: NexusFinalizeOptions(pipelineStatusPollOptions: .init(timeout: 0.001))
            )
        }
        XCTAssertNotNil(torii.submittedHash)
        XCTAssertEqual(error.code, "status_wait_failed")
        XCTAssertEqual(error.submissionState, .submitted(transactionHashHex: try XCTUnwrap(torii.submittedHash)))
    }

    func testDeadlineAndCancellationReleaseCallerBeforeStalledWaiterReturns() async throws {
        for cancel in [false, true] {
            let started = expectation(description: "Status wait started")
            let finished = expectation(description: "Transfer returned to caller")
            let stopped = expectation(description: "Status waiter stopped")
            let (gate, release) = AsyncStream<Void>.makeStream()
            let torii = FakeToriiSubmitter()
            torii.beforeReturningStatus = {
                started.fulfill()
                // Simulate a transport which ignores cancellation until a late read completes.
                await Task {
                    var iterator = gate.makeAsyncIterator()
                    _ = await iterator.next()
                }.value
                XCTAssertTrue(Task.isCancelled)
                stopped.fulfill()
            }
            let client = makePollingClient(torii: torii)
            let session = try await client.startConnect()
            let input = sampleInput()
            let transfer = Task {
                defer { finished.fulfill() }
                return try await client.transferWithWallet(
                    session: session, input: input,
                    options: NexusFinalizeOptions(pipelineStatusPollOptions: .init(timeout: cancel ? 30 : 0.1))
                )
            }
            await fulfillment(of: [started], timeout: 2)
            if cancel { transfer.cancel() }
            await fulfillment(of: [finished], timeout: 2)
            release.finish()
            await fulfillment(of: [stopped], timeout: 2)
            let error = await expectNexusErrorAsync { _ = try await transfer.value }
            XCTAssertEqual(torii.submitCount, 1)
            XCTAssertEqual(torii.waitCount, 1)
            XCTAssertEqual(error.code, cancel ? "status_wait_aborted" : "status_wait_failed")
            XCTAssertEqual(error.submissionState, .submitted(transactionHashHex: try XCTUnwrap(torii.submittedHash)))
        }
    }

    func testCancelledDelegatedWaiterCannotReturnApplied() async throws {
        let torii = FakeToriiSubmitter()
        torii.beforeReturningStatus = { withUnsafeCurrentTask { $0?.cancel() } }
        let client = makePollingClient(torii: torii)
        let session = try await client.startConnect()
        let input = sampleInput()
        let transfer = Task {
            try await client.transferWithWallet(
                session: session, input: input,
                options: NexusFinalizeOptions(pipelineStatusPollOptions: .init(timeout: 0))
            )
        }
        do {
            _ = try await transfer.value
            XCTFail("A cancelled wait must not publish a receipt")
        } catch let error as NexusAppError {
            XCTAssertEqual(error.code, "status_wait_aborted")
            XCTAssertEqual(error.submissionState, .submitted(transactionHashHex: try XCTUnwrap(torii.submittedHash)))
        }
        XCTAssertNotNil(torii.submittedHash)
    }

    func testCancellationReachesQueuedSubmitterBeforeCancelReturns() async throws {
        let queued = expectation(description: "Waiting to start the POST")
        let stopped = expectation(description: "Cancelled before POST")
        let cancellation = DispatchSemaphore(value: 0)
        let (gate, release) = AsyncStream<Void>.makeStream()
        let torii = FakeToriiSubmitter()
        torii.beforeDispatch = {
            await withTaskCancellationHandler {
                queued.fulfill()
                await Task {
                    var iterator = gate.makeAsyncIterator()
                    _ = await iterator.next()
                }.value
            } onCancel: {
                cancellation.signal()
            }
            defer { stopped.fulfill() }
            try Task.checkCancellation()
            XCTFail("A cancelled worker must not start the POST")
        }
        let client = makePollingClient(torii: torii)
        let session = try await client.startConnect()
        let input = sampleInput()
        let transfer = Task {
            try await client.transferWithWallet(session: session, input: input)
        }
        await fulfillment(of: [queued], timeout: 2)
        transfer.cancel()
        XCTAssertEqual(cancellation.wait(timeout: .now()), .success)
        release.finish()
        await fulfillment(of: [stopped], timeout: 2)
        let error = await expectNexusErrorAsync { _ = try await transfer.value }
        XCTAssertEqual(error.code, "submit_failed")
        XCTAssertNil(torii.submittedHash)
        XCTAssertEqual(torii.waitCount, 0)
    }

    func testCancellationBeforeAcknowledgementRetainsHashWithoutWaitingForSubmitter() async throws {
        for wait in [true, false] {
            let started = expectation(description: "Signed transaction dispatched")
            let returned = expectation(description: "Cancelled caller released")
            let stopped = expectation(description: "Late submitter finished")
            let (gate, release) = AsyncStream<Void>.makeStream()
            let torii = FakeToriiSubmitter()
            torii.minimalAcknowledgement = !wait
            torii.beforeAcknowledgement = {
                started.fulfill()
                // The transport continues the POST despite cancellation.
                await Task {
                    var iterator = gate.makeAsyncIterator()
                    _ = await iterator.next()
                }.value
                XCTAssertTrue(Task.isCancelled)
                stopped.fulfill()
            }
            let client = makePollingClient(torii: torii)
            let session = try await client.startConnect()
            let input = sampleInput()
            let transfer = Task {
                defer { returned.fulfill() }
                return try await client.transferWithWallet(
                    session: session, input: input,
                    options: NexusFinalizeOptions(waitForFinalStatus: wait)
                )
            }
            await fulfillment(of: [started], timeout: 2)
            transfer.cancel()
            await fulfillment(of: [returned], timeout: 2)
            release.finish()
            await fulfillment(of: [stopped], timeout: 2)
            let error = await expectNexusErrorAsync { _ = try await transfer.value }
            XCTAssertEqual(error.code, "submit_failed")
            XCTAssertEqual(error.submissionState, .unknown(transactionHashHex: try XCTUnwrap(torii.submittedHash)))
            XCTAssertEqual(torii.submitCount, 1)
            XCTAssertEqual(torii.waitCount, 0)
        }
    }

    func testPrecancelledTransferSkipsSigningAndSubmission() async throws {
        let connect = FakeConnect()
        let torii = FakeToriiSubmitter()
        let client = makePollingClient(connect: connect, torii: torii)
        let session = try await client.startConnect()
        let input = sampleInput()
        let transfer = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await client.transferWithWallet(session: session, input: input)
        }
        do {
            _ = try await transfer.value
            XCTFail("A cancelled transfer must not request a signature or submit")
        } catch is CancellationError {}
        XCTAssertNil(connect.lastSignable)
        XCTAssertNil(torii.submittedHash)
    }

    func testBuildTransferDraftFailsClosedWithoutSigningPublicKey() throws {
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID)
        )

        let error = try expectNexusError {
            _ = try client.buildTransferDraft(input: sampleInput())
        }

        XCTAssertEqual(error.code, "missing_signing_public_key")
    }

    func testBuildTransferDraftUsesSharedFixturePayload() throws {
        let fixture = try Self.sharedNexusFixture()
        let client = NexusAppClient(
            config: NexusAppConfig(
                networkId: fixture.networkID,
                accountChainDiscriminant: fixture.accountChainDiscriminant,
                authority: fixture.authority,
                signingPublicKey: fixture.signingPublicKey
            )
        )

        let draft = try client.buildTransferDraft(input: fixture.input)

        XCTAssertEqual(draft.input.creationTimeMs, fixture.input.creationTimeMs)
        XCTAssertEqual(draft.signable.payloadHashHex, fixture.payloadHashHex)
        XCTAssertEqual(draft.signable.payloadBytes, fixture.payloadBytes)
    }

    func testNexusTransferResolvesCreationTimeOnceForDraftAndPayload() throws {
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID, signingPublicKey: Self.publicKey)
        )
        let sample = sampleInput()
        let draft = try client.buildTransferDraft(input: NexusTransferInput(
            sourceAssetID: sample.sourceAssetID,
            quantity: sample.quantity,
            destinationAccountID: sample.destinationAccountID,
            feePayment: sample.feePayment
        ))
        let creationTimeMs = try XCTUnwrap(draft.input.creationTimeMs)
        XCTAssertGreaterThan(creationTimeMs, 0)
        var reader = CanonicalNoritoReader(data: draft.signable.payloadBytes)
        _ = try reader.readCompactField() // network
        _ = try reader.readCompactField() // authority
        XCTAssertEqual(try reader.readCompactField(), CompactNorito.encodeUInt64(creationTimeMs))

        let rebuilt = try client.buildTransferDraft(input: draft.input)
        XCTAssertEqual(rebuilt.input.creationTimeMs, creationTimeMs)
        XCTAssertEqual(rebuilt.signable.payloadBytes, draft.signable.payloadBytes)
        XCTAssertEqual(rebuilt.signable.payloadHashHex, draft.signable.payloadHashHex)
    }

    func testNexusTransferDefaultsLifetimeAndRejectsZeroLifetimeOrNonce() throws {
        let config = NexusAppConfig(networkId: TestNetworkIds.canonical,
                                    accountChainDiscriminant: Self.accountChainDiscriminant,
                                    authority: Self.accountID, signingPublicKey: Self.publicKey)
        let client = NexusAppClient(config: config)
        let codec = SwiftNexusTransactionCodec()
        let sample = sampleInput()
        func input(ttlMs: UInt64? = nil, nonce: UInt32? = nil) -> NexusTransferInput {
            NexusTransferInput(sourceAssetID: sample.sourceAssetID,
                               quantity: sample.quantity,
                               destinationAccountID: sample.destinationAccountID,
                               feePayment: sample.feePayment,
                               creationTimeMs: sample.creationTimeMs,
                               ttlMs: ttlMs, nonce: nonce)
        }
        func encode(_ value: NexusTransferInput) throws -> Data {
            try codec.buildTransferPayload(input: value, config: config, authority: Self.accountID)
        }
        let draft = try client.buildTransferDraft(input: input())
        XCTAssertEqual(draft.input.ttlMs, 100_000)
        XCTAssertEqual(draft.signable.payloadBytes, try encode(input(ttlMs: 100_000)))
        XCTAssertEqual(draft.signable.payloadBytes, try encode(input()))
        var reader = CanonicalNoritoReader(data: draft.signable.payloadBytes)
        for _ in 0..<4 { _ = try reader.readCompactField() }
        XCTAssertEqual(try reader.readCompactField(),
                       try CompactNorito.encodeOption(UInt64(100_000), encode: CompactNorito.encodeUInt64))
        XCTAssertEqual(try reader.readCompactField(), Data([0]))
        XCTAssertNotEqual(try encode(input(ttlMs: 1)), draft.signable.payloadBytes)
        for invalid in [input(ttlMs: 0), input(nonce: 0)] {
            XCTAssertThrowsError(try client.buildTransferDraft(input: invalid))
            XCTAssertThrowsError(try encode(invalid))
        }
    }

    func testNexusFacadeRejectsWrongChainTransferAndApprovalAccounts() async throws {
        let fixture = try Self.sharedNexusFixture()
        let destination = try AccountAddress.parseEncoded(
            fixture.input.destinationAccountID,
            expectedPrefix: fixture.accountChainDiscriminant
        )
        let wrongChainDestination = try destination.toI105(
            chainDiscriminant: fixture.accountChainDiscriminant + 1
        )
        let client = NexusAppClient(
            config: NexusAppConfig(
                networkId: fixture.networkID,
                accountChainDiscriminant: fixture.accountChainDiscriminant,
                authority: fixture.authority,
                signingPublicKey: fixture.signingPublicKey
            )
        )
        let wrongChainInput = NexusTransferInput(
            sourceAssetID: fixture.input.sourceAssetID,
            quantity: fixture.input.quantity,
            destinationAccountID: wrongChainDestination,
            feePayment: fixture.input.feePayment,
            authority: fixture.input.authority,
            signingPublicKey: fixture.input.signingPublicKey,
            creationTimeMs: fixture.input.creationTimeMs,
            ttlMs: fixture.input.ttlMs,
            nonce: fixture.input.nonce,
            metadata: fixture.input.metadata
        )

        let transferError = try expectNexusError {
            _ = try client.buildTransferDraft(input: wrongChainInput)
        }
        XCTAssertEqual(transferError.code, "invalid_account_id")

        let invalidScopeInput = NexusTransferInput(
            sourceAssetID: "\(fixture.input.sourceAssetID)#dataspace:01",
            quantity: fixture.input.quantity,
            destinationAccountID: fixture.input.destinationAccountID,
            feePayment: fixture.input.feePayment
        )
        let scopeError = try expectNexusError {
            _ = try client.buildTransferDraft(input: invalidScopeInput)
        }
        XCTAssertEqual(scopeError.code, "invalid_account_id")

        let authority = try AccountAddress.parseEncoded(
            fixture.authority,
            expectedPrefix: fixture.accountChainDiscriminant
        )
        let wrongChainAuthority = try authority.toI105(
            chainDiscriminant: fixture.accountChainDiscriminant + 1
        )
        let approvalClient = NexusAppClient(
            config: NexusAppConfig(
                networkId: fixture.networkID,
                accountChainDiscriminant: fixture.accountChainDiscriminant
            ),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(
                    accountID: wrongChainAuthority,
                    signingPublicKey: fixture.signingPublicKey
                )
            )
        )
        let approvalError = await expectNexusErrorAsync {
            _ = try await approvalClient.awaitApproval(
                session: NexusConnectSession(
                    sessionID: "wrong-chain",
                    walletLaunchURI: URL(string: "sora://wallet/connect")!
                )
            )
        }
        XCTAssertEqual(approvalError.code, "invalid_account_id")
    }

    func testBuildTransferDraftRejectsInvalidQuantityBeforeCustomCodec() throws {
        let client = NexusAppClient(
            config: NexusAppConfig(
                networkId: TestNetworkIds.canonical,
                accountChainDiscriminant: Self.accountChainDiscriminant,
                authority: Self.accountID,
                signingPublicKey: Self.publicKey
            ),
            transactionCodec: PermissiveNexusCodec()
        )

        for quantity in ["-1", "+1", "01", "1.0", " 1", "1e0"] {
            let input = NexusTransferInput(
                sourceAssetID: "\(Self.assetDefinitionID)#\(Self.accountID)",
                quantity: quantity,
                destinationAccountID: Self.destinationAccountID,
                feePayment: .authority(chargeLimits: [], gasLimit: nil),
            )
            XCTAssertThrowsError(try client.buildTransferDraft(input: input), quantity) { error in
                XCTAssertTrue(error is KotodamaNumericV1Error)
            }
        }
    }

    func testFinalizeAndSubmitUsesSharedFixtureSignedTransactionHash() async throws {
        let fixture = try Self.sharedNexusFixture()
        let torii = FakeToriiSubmitter()
        let client = NexusAppClient(
            config: NexusAppConfig(
                networkId: fixture.networkID,
                accountChainDiscriminant: fixture.accountChainDiscriminant,
                authority: fixture.authority,
                signingPublicKey: fixture.signingPublicKey
            ),
            toriiSubmitter: torii
        )
        let draft = try client.buildTransferDraft(input: fixture.input)

        let receipt = try await client.finalizeAndSubmit(
            signable: draft.signable,
            signature: NexusWalletSignature(signature: fixture.walletSignature, algorithm: "ed25519"),
            options: NexusFinalizeOptions(waitForFinalStatus: false)
        )

        XCTAssertEqual(receipt.transactionHashHex, fixture.signedTransactionHashHex)
        XCTAssertEqual(receipt.signedTransaction.hashHex, fixture.signedTransactionHashHex)
        XCTAssertEqual(torii.submittedHash, fixture.signedTransactionHashHex)
    }

    func testMlDsaWalletTransferMatchesRustSignedWire() async throws {
        let fixture = try Self.sharedNexusFixture("nexus_connect_transfer_ml_dsa_v1.json")
        let torii = FakeToriiSubmitter()
        let connect = SignatureConnect(signature: fixture.walletSignature, algorithm: fixture.algorithm)
        let config = NexusAppConfig(networkId: fixture.networkID,
                                    accountChainDiscriminant: fixture.accountChainDiscriminant,
                                    authority: fixture.authority,
                                    signingPublicKey: fixture.signingPublicKey)
        let client = NexusAppClient(config: config, connectTransport: connect, toriiSubmitter: torii)
        let session = NexusConnectSession(sessionID: "s1", walletLaunchURI: URL(string: "sora://wallet/connect")!,
                                          approvedAccount: fixture.authority, signingPublicKey: fixture.signingPublicKey)
        let signable = try client.buildTransferDraft(input: fixture.input).signable
        XCTAssertEqual(signable.signatureAlgorithm, "ml-dsa")
        XCTAssertEqual(signable.payloadBytes, fixture.payloadBytes)
        XCTAssertEqual(signable.payloadHashHex, fixture.payloadHashHex)

        let other = try Self.sharedNexusFixture()
        let substituted = NexusSignableTransaction(payloadBytes: other.payloadBytes,
                                                  payloadHashHex: other.payloadHashHex,
                                                  authority: fixture.authority,
                                                  signingPublicKey: fixture.signingPublicKey,
                                                  signatureAlgorithm: fixture.algorithm)
        let mismatch = await expectNexusErrorAsync {
            _ = try await client.requestSignature(session: session, signable: substituted)
        }
        XCTAssertEqual(mismatch.code, "approval_account_mismatch")
        XCTAssertNil(connect.lastSignable)
        let wrongSuite = await expectNexusErrorAsync {
            _ = try await client.finalizeAndSubmit(
                signable: signable, signature: NexusWalletSignature(signature: fixture.walletSignature, algorithm: "ed25519"))
        }
        XCTAssertEqual(wrongSuite.code, "unsupported_signature_algorithm")
        var damaged = fixture.walletSignature
        damaged[0] ^= 1
        let wrongSignature = await expectNexusErrorAsync {
            _ = try await client.finalizeAndSubmit(
                signable: signable, signature: NexusWalletSignature(signature: damaged, algorithm: fixture.algorithm))
        }
        XCTAssertEqual(wrongSignature.code, "invalid_signature")
        XCTAssertNil(torii.submittedHash)

        let signature = try await client.requestSignature(session: session, signable: signable)
        let receipt = try await client.finalizeAndSubmit(signable: signable, signature: signature,
                                                        options: NexusFinalizeOptions(waitForFinalStatus: false))
        XCTAssertEqual(receipt.signedTransaction.norito, try XCTUnwrap(fixture.signedVersioned))
        XCTAssertEqual(receipt.transactionHashHex, fixture.signedTransactionHashHex)
        XCTAssertEqual(torii.submittedHash, fixture.signedTransactionHashHex)
    }

    func testGostControllerSignsNexusTransfer() async throws {
        let algorithm = SigningAlgorithm.gost2012_256A
        let pair = try XCTUnwrap(NoritoNativeBridge.shared.keypairFromSeed(algorithm: algorithm, seed: Data(repeating: 0x51, count: 32)))
        let authority = try AccountAddress.fromAccount(publicKey: pair.publicKey, algorithm: algorithm.wireName)
            .toI105(chainDiscriminant: Self.accountChainDiscriminant)
        let torii = FakeToriiSubmitter()
        let client = NexusAppClient(config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                                          accountChainDiscriminant: Self.accountChainDiscriminant,
                                                          authority: authority,
                                                          signingPublicKey: pair.publicKey),
                                    toriiSubmitter: torii)
        let input = NexusTransferInput(sourceAssetID: "\(Self.assetDefinitionID)#\(authority)", quantity: "1",
                                       destinationAccountID: Self.destinationAccountID,
                                       feePayment: .authority(chargeLimits: [], gasLimit: nil), ttlMs: 30_000)
        let signable = try client.buildTransferDraft(input: input).signable
        XCTAssertEqual(signable.signatureAlgorithm, algorithm.wireName)
        let signature = try XCTUnwrap(NoritoNativeBridge.shared.signDetached(algorithm: algorithm, privateKey: pair.privateKey,
                                                                            message: IrohaHash.hash(signable.payloadBytes)))
        let receipt = try await client.finalizeAndSubmit(
            signable: signable, signature: NexusWalletSignature(signature: signature, algorithm: algorithm.wireName),
            options: NexusFinalizeOptions(waitForFinalStatus: false))
        XCTAssertEqual(torii.submittedHash, receipt.transactionHashHex)
    }

    func testFinalizeAndSubmitRejectsNumericAlgorithmAlias() async throws {
        let fixture = try Self.sharedNexusFixture()
        let torii = FakeToriiSubmitter()
        let client = NexusAppClient(
            config: NexusAppConfig(
                networkId: fixture.networkID,
                accountChainDiscriminant: fixture.accountChainDiscriminant,
                authority: fixture.authority,
                signingPublicKey: fixture.signingPublicKey
            ),
            toriiSubmitter: torii
        )
        let draft = try client.buildTransferDraft(input: fixture.input)
        let signable = NexusSignableTransaction(payloadBytes: draft.signable.payloadBytes,
                                                payloadHashHex: draft.signable.payloadHashHex,
                                                authority: draft.signable.authority,
                                                signingPublicKey: draft.signable.signingPublicKey,
                                                signatureAlgorithm: "0")

        let error = await expectNexusErrorAsync {
            _ = try await client.finalizeAndSubmit(
                signable: signable,
                signature: NexusWalletSignature(signature: fixture.walletSignature, algorithm: "0")
            )
        }
        XCTAssertEqual(error.code, "unsupported_signature_algorithm")
        XCTAssertNil(torii.submittedHash)
    }

    func testFinalizeAndSubmitRejectsUnsupportedSignatureAlgorithm() async throws {
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID,
                                   signingPublicKey: Self.publicKey),
            toriiSubmitter: FakeToriiSubmitter()
        )
        let draft = try client.buildTransferDraft(input: sampleInput())

        for algorithm in [
            "",
            " ",
            "\t",
            "\n",
            "\u{00A0}",
            "ed25519 ",
            " ed25519",
            "\ted25519",
            "ed25519\n",
            "ed25519\u{00A0}",
            "0 ",
            " 0",
            "\t0",
            "00",
            "\u{FF10}",
            "secp256k1",
            "ed\t25519",
            "ed\u{0000}25519",
            "ed\u{001F}25519",
            "ed\u{007F}25519",
            "ed\u{200B}25519",
            "\u{0435}d25519",
            "ed\u{FF0D}25519",
            "ED25519",
            "Ed25519",
            " ED25519 ",
        ] {
            let error = await expectNexusErrorAsync {
                _ = try await client.finalizeAndSubmit(
                    signable: draft.signable,
                    signature: NexusWalletSignature(signature: Data(repeating: 0x07, count: 64),
                                                     algorithm: algorithm)
                )
            }

            XCTAssertEqual(error.code, "unsupported_signature_algorithm", String(reflecting: algorithm))
        }

        for algorithm in [
            "",
            " ",
            "ed25519 ",
            " ed25519",
            "0 ",
            " 0",
            "00",
            "ED25519",
            "ed\u{0000}25519",
            "ed\u{200B}25519",
            "\u{0435}d25519",
        ] {
            let signable = NexusSignableTransaction(payloadBytes: draft.signable.payloadBytes,
                                                    payloadHashHex: draft.signable.payloadHashHex,
                                                    authority: draft.signable.authority,
                                                    signingPublicKey: draft.signable.signingPublicKey,
                                                    signatureAlgorithm: algorithm)
            let signableError = await expectNexusErrorAsync {
                _ = try await client.finalizeAndSubmit(
                    signable: signable,
                    signature: NexusWalletSignature(signature: Self.placeholderSignature, algorithm: "ed25519")
                )
            }
            XCTAssertEqual(signableError.code, "unsupported_signature_algorithm", String(reflecting: algorithm))
        }
    }

    func testRequestSignatureRejectsUnsupportedSignatureAlgorithmsAtTransportBoundary() async throws {
        let session = NexusConnectSession(sessionID: "session-1",
                                          walletLaunchURI: URL(string: "sora://wallet/connect")!,
                                          approvedAccount: Self.accountID,
                                          signingPublicKey: Self.publicKey)
        let config = NexusAppConfig(networkId: TestNetworkIds.canonical,
                                    accountChainDiscriminant: Self.accountChainDiscriminant,
                                    authority: Self.accountID,
                                    signingPublicKey: Self.publicKey)
        let signable = try NexusAppClient(config: config).buildTransferDraft(input: sampleInput()).signable

        for algorithm in ["", "ed25519 ", " 0", "ED25519", "ed\u{200B}25519"] {
            let connect = SignatureConnect(signature: Self.placeholderSignature)
            let client = NexusAppClient(config: NexusAppConfig(
                networkId: TestNetworkIds.canonical,
                accountChainDiscriminant: Self.accountChainDiscriminant
            ),
                                        connectTransport: connect)
            let badSignable = NexusSignableTransaction(payloadBytes: signable.payloadBytes,
                                                       payloadHashHex: signable.payloadHashHex,
                                                       authority: signable.authority,
                                                       signingPublicKey: signable.signingPublicKey,
                                                       signatureAlgorithm: algorithm)

            let error = await expectNexusErrorAsync {
                _ = try await client.requestSignature(session: session, signable: badSignable)
            }

            XCTAssertEqual(error.code, "unsupported_signature_algorithm", String(reflecting: algorithm))
            XCTAssertNil(connect.lastSignable)
        }

        for algorithm in ["ed25519 ", " 0", "\u{FF10}", "ed\u{0000}25519", "\u{0435}d25519"] {
            let connect = SignatureConnect(
                signature: Self.placeholderSignature,
                algorithm: algorithm
            )
            let client = NexusAppClient(config: NexusAppConfig(
                networkId: TestNetworkIds.canonical,
                accountChainDiscriminant: Self.accountChainDiscriminant
            ),
                                        connectTransport: connect)

            let error = await expectNexusErrorAsync {
                _ = try await client.requestSignature(session: session, signable: signable)
            }

            XCTAssertEqual(error.code, "unsupported_signature_algorithm", String(reflecting: algorithm))
            XCTAssertNotNil(connect.lastSignable)
        }
    }

    func testAwaitApprovalRejectsMissingAccountAndSigningKey() async throws {
        let missingAccount = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(accountID: "")
            )
        )
        let accountError = await expectNexusErrorAsync {
            _ = try await missingAccount.awaitApproval(
                session: NexusConnectSession(sessionID: "session-1",
                                             walletLaunchURI: URL(string: "sora://wallet/connect")!)
            )
        }
        XCTAssertEqual(accountError.code, "approval_missing_account")

        let missingKey = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(accountID: Self.accountID)
            )
        )
        let keyError = await expectNexusErrorAsync {
            _ = try await missingKey.awaitApproval(
                session: NexusConnectSession(sessionID: "session-1",
                                             walletLaunchURI: URL(string: "sora://wallet/connect")!)
            )
        }
        XCTAssertEqual(keyError.code, "missing_signing_public_key")

        let invalidKey = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(accountID: Self.accountID,
                                               signingPublicKey: Data(repeating: 0x01, count: 31))
            )
        )
        let invalidKeyError = await expectNexusErrorAsync {
            _ = try await invalidKey.awaitApproval(
                session: NexusConnectSession(sessionID: "session-1",
                                             walletLaunchURI: URL(string: "sora://wallet/connect")!)
            )
        }
        XCTAssertEqual(invalidKeyError.code, "invalid_signing_public_key")
    }

    func testAwaitApprovalRejectsFixtureKeyAndSessionSubstitution() async throws {
        let fixture = try Self.loadNexusFixture()
        let connectFixture = try XCTUnwrap(fixture["connect"] as? [String: Any])
        let transferFixture = try XCTUnwrap(fixture["transfer_input"] as? [String: Any])
        let discriminantNumber = try XCTUnwrap(
            transferFixture["account_chain_discriminant"] as? NSNumber
        )
        let chainDiscriminant = UInt16(discriminantNumber.uint64Value)
        let networkID = try NetworkId(
            literal: XCTUnwrap(transferFixture["network_id"] as? String)
        )
        let callerSessionID = try XCTUnwrap(connectFixture["sid"] as? String)
        let callerWalletLaunchURIText = try XCTUnwrap(
            connectFixture["wallet_launch_uri"] as? String
        )
        let callerWalletLaunchURI = try XCTUnwrap(URL(string: callerWalletLaunchURIText))
        let callerSession = NexusConnectSession(
            sessionID: callerSessionID,
            walletLaunchURI: callerWalletLaunchURI
        )

        let keyCase = try Self.errorCase(
            fixture,
            named: "approval signing key mismatch"
        )
        let keyApproval = try XCTUnwrap(keyCase["approval_frame"] as? [String: Any])
        let keyClient = NexusAppClient(
            config: NexusAppConfig(
                networkId: networkID,
                accountChainDiscriminant: chainDiscriminant
            ),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(
                    accountID: try XCTUnwrap(keyApproval["account_id"] as? String),
                    signingPublicKey: try Self.hexData(
                        try XCTUnwrap(keyApproval["signing_public_key_hex"] as? String)
                    )
                )
            )
        )
        let keyError = await expectNexusErrorAsync {
            _ = try await keyClient.awaitApproval(session: callerSession)
        }
        XCTAssertEqual(keyError.code, try XCTUnwrap(keyCase["expected_code"] as? String))

        let sessionCase = try Self.errorCase(
            fixture,
            named: "approval session substitution"
        )
        let sessionApproval = try XCTUnwrap(
            sessionCase["approval_frame"] as? [String: Any]
        )
        let substituted = try XCTUnwrap(sessionApproval["session"] as? [String: Any])
        let sessionClient = NexusAppClient(
            config: NexusAppConfig(
                networkId: networkID,
                accountChainDiscriminant: chainDiscriminant
            ),
            connectTransport: ApprovalConnect(
                approval: NexusApprovedAccount(
                    accountID: try XCTUnwrap(sessionApproval["account_id"] as? String),
                    signingPublicKey: try Self.hexData(
                        try XCTUnwrap(sessionApproval["signing_public_key_hex"] as? String)
                    ),
                    session: NexusConnectSession(
                        sessionID: try XCTUnwrap(substituted["sid"] as? String),
                        walletLaunchURI: try XCTUnwrap(
                            URL(
                                string: try XCTUnwrap(
                                    substituted["wallet_launch_uri"] as? String
                                )
                            )
                        )
                    )
                )
            )
        )
        let sessionError = await expectNexusErrorAsync {
            _ = try await sessionClient.awaitApproval(session: callerSession)
        }
        XCTAssertEqual(
            sessionError.code,
            try XCTUnwrap(sessionCase["expected_code"] as? String)
        )
        XCTAssertEqual(callerSession.sessionID, callerSessionID)
        XCTAssertEqual(callerSession.walletLaunchURI.absoluteString, callerWalletLaunchURIText)
    }

    func testTransferWithWalletRejectsAuthorityMismatchBeforeSigning() async throws {
        let connect = FakeConnect()
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   signingPublicKey: Self.publicKey),
            connectTransport: connect,
            toriiSubmitter: FakeToriiSubmitter()
        )
        let session = NexusConnectSession(sessionID: "session-1",
                                          walletLaunchURI: URL(string: "sora://wallet/connect")!,
                                          approvedAccount: Self.accountID,
                                          signingPublicKey: Self.publicKey)

        let error = await expectNexusErrorAsync {
            _ = try await client.transferWithWallet(
                session: session,
                input: NexusTransferInput(sourceAssetID: "\(Self.assetDefinitionID)#\(Self.destinationAccountID)",
                                          quantity: "12.34",
                                          destinationAccountID: Self.destinationAccountID,
                                          feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                          authority: Self.destinationAccountID,
                                          signingPublicKey: Self.publicKey)
            )
        }

        XCTAssertEqual(error.code, "approval_account_mismatch")
        XCTAssertNil(connect.lastSignable)
    }

    func testFinalizeAndSubmitRejectsInvalidSignatureLength() async throws {
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID,
                                   signingPublicKey: Self.publicKey),
            toriiSubmitter: FakeToriiSubmitter()
        )
        let draft = try client.buildTransferDraft(input: sampleInput())

        let error = await expectNexusErrorAsync {
            _ = try await client.finalizeAndSubmit(
                signable: draft.signable,
                signature: NexusWalletSignature(signature: Data(repeating: 0x07, count: 63), algorithm: "ed25519")
            )
        }

        XCTAssertEqual(error.code, "invalid_signature")
    }

    func testFinalizeAndSubmitRejectsInvalidSignatureBytes() async throws {
        let client = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID,
                                   signingPublicKey: Self.publicKey),
            toriiSubmitter: FakeToriiSubmitter()
        )
        let draft = try client.buildTransferDraft(input: sampleInput())

        let error = await expectNexusErrorAsync {
            _ = try await client.finalizeAndSubmit(
                signable: draft.signable,
                signature: NexusWalletSignature(signature: Data(repeating: 0x07, count: 64), algorithm: "ed25519")
            )
        }

        XCTAssertEqual(error.code, "invalid_signature")
    }

    func testOrdinarySubmissionRequiresBothReceiptHashesEvenWithoutPolling() async throws {
        for wait in [true, false] {
            for signedHash in [nil, String(repeating: "f", count: 64)] {
                let torii = FakeToriiSubmitter()
                torii.receiptSignedHash = { _ in signedHash }
                let client = makePollingClient(torii: torii)
                let session = try await client.startConnect()
                let error = await expectNexusErrorAsync {
                    _ = try await client.transferWithWallet(
                        session: session, input: self.sampleInput(),
                        options: NexusFinalizeOptions(waitForFinalStatus: wait)
                    )
                }
                XCTAssertEqual(error.code, "transaction_hash_mismatch")
                XCTAssertEqual(error.submissionState, .unknown(transactionHashHex: try XCTUnwrap(torii.submittedHash)))
                XCTAssertEqual(torii.submitCount, 1)
                XCTAssertEqual(torii.waitCount, 0)
            }
        }
    }

    func testSubmissionAndWaitFailuresKeepTheLocalHashWithoutReplay() async throws {
        let cases: [(FakeToriiSubmitter, String, Bool)] = [
            (FakeToriiSubmitter(submitError: FakeToriiError.down), "submit_failed", false),
            (FakeToriiSubmitter(submitError: CancellationError()), "submit_failed", false),
            (FakeToriiSubmitter(responseHash: String(repeating: "f", count: 64)), "transaction_hash_mismatch", false),
            (FakeToriiSubmitter(statusError: FakeToriiError.timeout), "status_wait_failed", true),
            (FakeToriiSubmitter(statusError: CancellationError()), "status_wait_aborted", true),
            (FakeToriiSubmitter(status: "Committed"), "status_wait_non_applied", true),
        ]
        for (torii, code, acknowledged) in cases {
            let client = makePollingClient(torii: torii)
            let session = try await client.startConnect()
            let error = await expectNexusErrorAsync {
                _ = try await client.transferWithWallet(session: session, input: self.sampleInput())
            }
            let hash = try XCTUnwrap(torii.submittedHash)
            XCTAssertEqual(error.code, code)
            XCTAssertEqual(torii.submitCount, 1)
            XCTAssertEqual(torii.waitCount, acknowledged ? 1 : 0)
            XCTAssertEqual(error.submissionState, acknowledged ? .submitted(transactionHashHex: hash)
                                                               : .unknown(transactionHashHex: hash))
        }
    }

    func testSuccessfulMinimalAcknowledgementStillPollsTheLocalHash() async throws {
        let torii = FakeToriiSubmitter()
        torii.minimalAcknowledgement = true
        let client = makePollingClient(torii: torii)
        let session = try await client.startConnect()
        let receipt = try await client.transferWithWallet(session: session, input: sampleInput())
        XCTAssertNil(receipt.submission)
        XCTAssertEqual(receipt.transactionHashHex, torii.submittedHash)
        XCTAssertEqual(receipt.finalStatus, "Applied")
        XCTAssertEqual(torii.submitCount, 1)
        XCTAssertEqual(torii.waitCount, 1)
    }

    func testFinalizeAndSubmitRejectsHashMismatchAndMapsSubmitStatusFailures() async throws {
        let draftClient = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant,
                                   authority: Self.accountID,
                                   signingPublicKey: Self.publicKey),
            toriiSubmitter: FakeToriiSubmitter()
        )
        let draft = try draftClient.buildTransferDraft(input: sampleInput())
        let signature = NexusWalletSignature(
            signature: try Self.signingKey.signature(
                for: IrohaHash.hash(draft.signable.payloadBytes)
            ), algorithm: "ed25519"
        )

        let mismatchClient = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            toriiSubmitter: FakeToriiSubmitter(responseHash: String(repeating: "f", count: 64))
        )
        let mismatchError = await expectNexusErrorAsync {
            _ = try await mismatchClient.finalizeAndSubmit(signable: draft.signable,
                                                           signature: signature)
        }
        XCTAssertEqual(mismatchError.code, "transaction_hash_mismatch")

        let submitFailureClient = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            toriiSubmitter: FakeToriiSubmitter(submitError: FakeToriiError.down)
        )
        let submitError = await expectNexusErrorAsync {
            _ = try await submitFailureClient.finalizeAndSubmit(signable: draft.signable,
                                                                signature: signature)
        }
        XCTAssertEqual(submitError.code, "submit_failed")

        let statusFailureClient = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            toriiSubmitter: FakeToriiSubmitter(statusError: FakeToriiError.timeout)
        )
        let statusError = await expectNexusErrorAsync {
            _ = try await statusFailureClient.finalizeAndSubmit(signable: draft.signable,
                                                                signature: signature)
        }
        XCTAssertEqual(statusError.code, "status_wait_failed")

        let committedStatusClient = NexusAppClient(
            config: NexusAppConfig(networkId: TestNetworkIds.canonical,
                                   accountChainDiscriminant: Self.accountChainDiscriminant),
            toriiSubmitter: FakeToriiSubmitter(status: "Committed")
        )
        let committedStatusError = await expectNexusErrorAsync {
            _ = try await committedStatusClient.finalizeAndSubmit(signable: draft.signable,
                                                                  signature: signature)
        }
        XCTAssertEqual(committedStatusError.code, "status_wait_non_applied")
    }

    func testSwiftTransferPayloadMatchesRustAssetFrames() throws {
        // The fixture keys name the two tools/kotlin-fixture-gen commands.
        let rows = try Self.loadNexusFixture("nexus_transfer_asset_v1.json")
        let codec = SwiftNexusTransactionCodec()
        let config = NexusAppConfig(networkId: TestNetworkIds.canonical, accountChainDiscriminant: 369)
        for name in ["transfer-asset", "transfer-asset-scoped"] {
            let row = try XCTUnwrap(rows[name] as? [String: String])
            let source = try XCTUnwrap(row["source_asset_id"])
            let asset = try XCTUnwrap(CanonicalNorito.parsePublicAssetIdLiteral(source))
            let scope = name == "transfer-asset" ? "global" : "dataspace:42"
            let request = ToriiAssetTransferRequest(
                authority: asset.accountId, assetDefinitionId: asset.assetDefinitionId, assetBalanceScope: scope,
                amount: try XCTUnwrap(row["quantity"]),
                destination: try XCTUnwrap(row["destination_account_id"]),
                feePayment: .authority(chargeLimits: [], gasLimit: nil),
                creationTimeMs: 1_700_000_000_000, transactionTtlMs: 30_000
            )
            let input = NexusTransferInput(
                sourceAssetID: source, quantity: request.amount, destinationAccountID: request.destination,
                feePayment: request.feePayment, creationTimeMs: request.creationTimeMs, ttlMs: request.transactionTtlMs
            )
            // The full payload always uses the Swift encoder, even with the native bridge loaded.
            let payload = try codec.buildTransferPayload(input: input, config: config, authority: request.authority)
            let draft = try ToriiCanonicalTransactionDraft.decode(
                transactionPayloadB64: payload.base64EncodedString(),
                signingMessageB64: IrohaHash.hash(payload).base64EncodedString(),
                context: name
            )
            try ToriiAssetTransferDraft.validateTransactionPayloadBindings(
                draft.payload, request: request, expectedNetworkId: config.networkId
            )
            var executable = CanonicalNoritoReader(data: draft.payload.executable)
            XCTAssertEqual(try executable.readUInt32LE(), 0)
            var instructions = CanonicalNoritoReader(data: try executable.readCompactField())
            XCTAssertEqual(try instructions.readUInt64LE(), 1)
            var instruction = CanonicalNoritoReader(data: try instructions.readCompactField())
            XCTAssertEqual(try instruction.readCompactField(), CompactNorito.encodeString("iroha.transfer"))
            let frame = try NoritoLayoutCodec.decodeBytesVec(instruction.readCompactField(), layout: .compact)
            XCTAssertEqual(frame, try Self.hexData(XCTUnwrap(row["transfer_box_hex"])), name)
            try instruction.requireFinished()
            try instructions.requireFinished()
            try executable.requireFinished()
        }
    }

    func testCompactAssetScopeRequiresExactDataSpaceIdRecord() throws {
        XCTAssertEqual(CompactNorito.encodeAssetBalanceScope(nil), Data([0, 0, 0, 0]))
        XCTAssertNil(try CompactNorito.decodeAssetBalanceScope(Data([0, 0, 0, 0])))
        for id in [UInt64(0), 42, UInt64(1) << 63, UInt64.max] {
            let expected = Data([1, 0, 0, 0, 9, 8]) + CompactNorito.encodeUInt64(id)
            XCTAssertEqual(CompactNorito.encodeAssetBalanceScope(id), expected)
            XCTAssertEqual(try CompactNorito.decodeAssetBalanceScope(expected), id)
        }
        let number = CompactNorito.encodeUInt64(42)
        let malformed: [Data] = [
            Data([0, 0, 0, 0, 0]), Data([2, 0, 0, 0]),
            Data([1, 0, 0, 0, 8]) + number,
            Data([1, 0, 0, 0, 8, 7]) + Data(number.dropLast()),
            Data([1, 0, 0, 0, 10, 9]) + number + Data([0]),
            Data([1, 0, 0, 0, 10, 8]) + number + Data([0]),
            Data([1, 0, 0, 0, 9, 8]) + number + Data([0]),
        ]
        for invalid in malformed {
            XCTAssertThrowsError(try CompactNorito.decodeAssetBalanceScope(invalid))
        }
    }

    func testSwiftTransferCodecRejectsNoncanonicalQuantitiesBeforeEncoding() throws {
        let codec = SwiftNexusTransactionCodec()
        let config = NexusAppConfig(networkId: TestNetworkIds.canonical,
                                    accountChainDiscriminant: Self.accountChainDiscriminant)
        for quantity in ["-1", "01", "1.0", "1.2300", " 1", "1e0"] {
            let input = NexusTransferInput(
                sourceAssetID: "\(Self.assetDefinitionID)#\(Self.accountID)",
                quantity: quantity,
                destinationAccountID: Self.destinationAccountID,
                feePayment: .authority(chargeLimits: [], gasLimit: nil),
            )
            XCTAssertThrowsError(
                try codec.buildTransferPayload(
                    input: input,
                    config: config,
                    authority: Self.accountID
                ),
                "accepted quantity \(quantity)"
            ) { error in
                XCTAssertTrue(error is KotodamaNumericV1Error)
            }
            XCTAssertThrowsError(
                try codec.buildTransferInstructionBox(
                    input: input,
                    accountChainDiscriminant: Self.accountChainDiscriminant
                ),
                "accepted instruction quantity \(quantity)"
            ) { error in
                XCTAssertTrue(error is KotodamaNumericV1Error)
            }
        }
    }

    private struct SharedNexusFixture {
        let networkID: NetworkId
        let accountChainDiscriminant: UInt16
        let authority: String
        let signingPublicKey: Data
        let input: NexusTransferInput
        let payloadBytes: Data
        let payloadHashHex: String
        let walletSignature: Data
        let algorithm: String
        let signedVersioned: Data?
        let signedTransactionHashHex: String
    }

    private static func sharedNexusFixture(_ name: String = "nexus_connect_transfer_v1.json") throws -> SharedNexusFixture {
        let fixture = try loadNexusFixture(name)
        let connect = try XCTUnwrap(fixture["connect"] as? [String: Any])
        let approval = try XCTUnwrap(connect["approval_frame"] as? [String: Any])
        let transfer = try XCTUnwrap(fixture["transfer_input"] as? [String: Any])
        let expected = try XCTUnwrap(fixture["expected"] as? [String: Any])
        let discriminantNumber = try XCTUnwrap(
            transfer["account_chain_discriminant"] as? NSNumber
        )
        guard discriminantNumber.uint64Value <= UInt16.max else {
            throw NexusAppError(code: "invalid_fixture",
                                message: "Fixture account chain discriminant must fit in UInt16.")
        }
        let discriminant = UInt16(discriminantNumber.uint64Value)
        let authority = try XCTUnwrap(transfer["authority"] as? String)
        let destination = try XCTUnwrap(transfer["destination_account_id"] as? String)
        let sourceAssetID = try XCTUnwrap(transfer["source_asset_id"] as? String)
        let sourceParts = sourceAssetID.split(separator: "#", omittingEmptySubsequences: false)
        guard (2...3).contains(sourceParts.count) else {
            throw NexusAppError(code: "invalid_fixture",
                                message: "Fixture source asset must contain one owner account.")
        }
        for account in [authority, destination, String(sourceParts[1])] {
            let address = try AccountAddress.parseEncoded(account,
                                                          expectedPrefix: discriminant)
            guard try address.toI105(chainDiscriminant: discriminant) == account else {
                throw NexusAppError(code: "invalid_fixture",
                                    message: "Fixture account is not canonical for its declared chain.")
            }
        }
        let metadata = try XCTUnwrap(transfer["metadata"] as? [String: String])
        let input = NexusTransferInput(
            sourceAssetID: sourceAssetID,
            quantity: try XCTUnwrap(transfer["quantity"] as? String),
            destinationAccountID: destination,
            feePayment: .authority(chargeLimits: [], gasLimit: nil),
            creationTimeMs: try XCTUnwrap(transfer["creation_time_ms"] as? NSNumber).uint64Value,
            ttlMs: try XCTUnwrap(transfer["ttl_ms"] as? NSNumber).uint64Value,
            nonce: UInt32(try XCTUnwrap(transfer["nonce"] as? NSNumber).uint64Value),
            metadata: metadata
        )
        return SharedNexusFixture(
            networkID: try NetworkId(
                literal: XCTUnwrap(transfer["network_id"] as? String)
            ),
            accountChainDiscriminant: discriminant,
            authority: authority,
            signingPublicKey: try hexData(
                try XCTUnwrap(approval["signing_public_key_hex"] as? String)
            ),
            input: input,
            payloadBytes: try hexData(
                try XCTUnwrap(expected["payload_bytes_hex"] as? String)
            ),
            payloadHashHex: try XCTUnwrap(expected["payload_hash_hex"] as? String),
            walletSignature: try hexData(
                try XCTUnwrap(expected["wallet_signature_hex"] as? String)
            ),
            algorithm: try XCTUnwrap(approval["signature_algorithm"] as? String),
            signedVersioned: try (expected["signed_transaction_versioned_hex"] as? String).map(hexData),
            signedTransactionHashHex: try XCTUnwrap(
                expected["signed_transaction_hash_hex"] as? String
            )
        )
    }

    private static func sampleInput() -> NexusTransferInput {
        NexusTransferInput(
            sourceAssetID: "\(assetDefinitionID)#\(accountID)",
            quantity: "12.34",
            destinationAccountID: destinationAccountID,
            feePayment: .authority(chargeLimits: [], gasLimit: nil),
            creationTimeMs: 1_700_000_000_000,
            ttlMs: 30_000,
            nonce: 7,
            metadata: ["purpose": "nexus-app-fixture"]
        )
    }

    private func sampleInput() -> NexusTransferInput {
        Self.sampleInput()
    }

    private static func loadNexusFixture(_ name: String = "nexus_connect_transfer_v1.json") throws -> [String: Any] {
        var url = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        while true {
            let candidate = url.appendingPathComponent("fixtures/sdk").appendingPathComponent(name)
            if FileManager.default.fileExists(atPath: candidate.path) {
                let data = try Data(contentsOf: candidate)
                let json = try JSONSerialization.jsonObject(with: data)
                guard let object = json as? [String: Any] else {
                    throw NexusAppError(code: "invalid_fixture", message: "fixture root must be an object")
                }
                return object
            }
            let parent = url.deletingLastPathComponent()
            if parent.path == url.path { break }
            url = parent
        }
        throw NexusAppError(code: "missing_fixture", message: "Nexus fixture was not found")
    }

    private static func errorCase(
        _ fixture: [String: Any],
        named name: String
    ) throws -> [String: Any] {
        let cases = try XCTUnwrap(fixture["error_cases"] as? [[String: Any]])
        return try XCTUnwrap(cases.first { ($0["name"] as? String) == name })
    }

    private static func hexData(_ hex: String) throws -> Data {
        guard hex.count % 2 == 0 else {
            throw NexusAppError(code: "invalid_hex", message: "hex length must be even")
        }
        var data = Data()
        var index = hex.startIndex
        while index < hex.endIndex {
            let next = hex.index(index, offsetBy: 2)
            guard let byte = UInt8(hex[index..<next], radix: 16) else {
                throw NexusAppError(code: "invalid_hex", message: "invalid hex byte")
            }
            data.append(byte)
            index = next
        }
        return data
    }

    private func expectNexusError(_ block: () throws -> Void) throws -> NexusAppError {
        do {
            try block()
        } catch let error as NexusAppError {
            return error
        }
        XCTFail("Expected NexusAppError")
        return NexusAppError(code: "missing_test_error", message: "Expected NexusAppError")
    }

    private func expectNexusErrorAsync(_ block: () async throws -> Void) async -> NexusAppError {
        do {
            try await block()
        } catch let error as NexusAppError {
            return error
        } catch {
            XCTFail("Expected NexusAppError, got \(error)")
            return NexusAppError(code: "wrong_test_error", message: "Expected NexusAppError")
        }
        XCTFail("Expected NexusAppError")
        return NexusAppError(code: "missing_test_error", message: "Expected NexusAppError")
    }

    private final class FakeConnect: NexusConnectTransport {
        private(set) var lastSignable: NexusSignableTransaction?

        func startConnect(options: NexusConnectOptions,
                          config: NexusAppConfig) async throws -> NexusConnectSession {
            let base = options.walletURIBase ?? URL(string: "sora://wallet/connect")!
            let sessionID = options.sessionID ?? "session-1"
            return NexusConnectSession(sessionID: sessionID,
                                       walletLaunchURI: URL(string: "\(base.absoluteString)?session=\(sessionID)")!,
                                       appId: config.appId,
                                       relayURL: config.relayURL,
                                       node: options.node ?? config.node)
        }

        func awaitApproval(session: NexusConnectSession,
                           config: NexusAppConfig) async throws -> NexusApprovedAccount {
            NexusApprovedAccount(accountID: NexusAppClientTests.accountID,
                                 signingPublicKey: NexusAppClientTests.publicKey)
        }

        func requestSignature(session: NexusConnectSession,
                              signable: NexusSignableTransaction,
                              config: NexusAppConfig) async throws -> NexusWalletSignature {
            lastSignable = signable
            XCTAssertEqual(signable.signatureAlgorithm, NexusSignatureAlgorithmEd25519)
            return NexusWalletSignature(
                signature: try NexusAppClientTests.signingKey.signature(
                    for: IrohaHash.hash(signable.payloadBytes)
                ), algorithm: "ed25519"
            )
        }
    }

    private final class SignatureConnect: NexusConnectTransport {
        private(set) var lastSignable: NexusSignableTransaction?
        private let signature: Data
        private let algorithm: String

        init(signature: Data, algorithm: String = NexusSignatureAlgorithmEd25519) {
            self.signature = signature
            self.algorithm = algorithm
        }

        func startConnect(options: NexusConnectOptions,
                          config: NexusAppConfig) async throws -> NexusConnectSession {
            NexusConnectSession(sessionID: "session-1",
                                walletLaunchURI: URL(string: "sora://wallet/connect")!)
        }

        func awaitApproval(session: NexusConnectSession,
                           config: NexusAppConfig) async throws -> NexusApprovedAccount {
            NexusApprovedAccount(accountID: NexusAppClientTests.accountID,
                                 signingPublicKey: NexusAppClientTests.publicKey)
        }

        func requestSignature(session: NexusConnectSession,
                              signable: NexusSignableTransaction,
                              config: NexusAppConfig) async throws -> NexusWalletSignature {
            lastSignable = signable
            return NexusWalletSignature(signature: signature, algorithm: algorithm)
        }
    }

    private final class ApprovalConnect: NexusConnectTransport {
        let approval: NexusApprovedAccount

        init(approval: NexusApprovedAccount) {
            self.approval = approval
        }

        func startConnect(options: NexusConnectOptions,
                          config: NexusAppConfig) async throws -> NexusConnectSession {
            NexusConnectSession(sessionID: "session-1",
                                walletLaunchURI: URL(string: "sora://wallet/connect")!)
        }

        func awaitApproval(session: NexusConnectSession,
                           config: NexusAppConfig) async throws -> NexusApprovedAccount {
            approval
        }

        func requestSignature(session: NexusConnectSession,
                              signable: NexusSignableTransaction,
                              config: NexusAppConfig) async throws -> NexusWalletSignature {
            throw NexusAppError(code: "unexpected_signature_request",
                                message: "signature request should not be called")
        }
    }

    private enum FakeToriiError: Error {
        case down
        case timeout
    }

    // Tests configure each fake before transfer and read its counters after the wait has started.
    private final class FakeToriiSubmitter: NexusToriiSubmitting, @unchecked Sendable {
        private(set) var submittedHash: String?
        private(set) var submitCount = 0
        private(set) var waitCount = 0
        var receiptSignedHash: (String) -> String? = { $0 }
        var minimalAcknowledgement = false
        var beforeDispatch: (() async throws -> Void)?
        var beforeAcknowledgement: (() async -> Void)?
        var beforeReturningStatus: (() async -> Void)?
        private let responseHash: String?
        private let submitError: Error?
        private let statusError: Error?
        private let status: String

        init(responseHash: String? = nil,
             submitError: Error? = nil,
             statusError: Error? = nil,
             status: String = "Applied") {
            self.responseHash = responseHash
            self.submitError = submitError
            self.statusError = statusError
            self.status = status
        }

        func submitNexusTransaction(_ envelope: SignedTransactionEnvelope) async throws -> ToriiSubmitTransactionResponse? {
            try await beforeDispatch?()
            submitCount += 1
            submittedHash = envelope.hashHex
            await beforeAcknowledgement?()
            if let submitError {
                throw submitError
            }
            if minimalAcknowledgement { return nil }
            return ToriiSubmitTransactionResponse(
                payload: ToriiSubmitTransactionResponse.Payload(
                    entrypointHash: responseHash ?? envelope.hashHex,
                    submittedAtMs: 1_700_000_000_500,
                    submittedAtHeight: 7,
                    signer: NexusAppClientTests.accountID,
                    signedTransactionHash: receiptSignedHash(envelope.hashHex)
                ),
                signature: "receipt-signature"
            )
        }

        func waitForNexusTransactionStatus(hashHex: String,
                                           options: PipelineStatusPollOptions) async throws -> String {
            waitCount += 1
            if let statusError {
                throw statusError
            }
            XCTAssertEqual(hashHex, submittedHash)
            await beforeReturningStatus?()
            return status
        }
    }
}

private struct PermissiveNexusCodec: NexusTransactionCodec {
    func buildTransferPayload(
        input _: NexusTransferInput,
        config _: NexusAppConfig,
        authority _: String
    ) throws -> Data {
        Data([1])
    }

    func finalizeSignedTransaction(
        signable: NexusSignableTransaction,
        signature: NexusWalletSignature
    ) throws -> SignedTransactionEnvelope {
        try SwiftNexusTransactionCodec().finalizeSignedTransaction(
            signable: signable,
            signature: signature
        )
    }
}
