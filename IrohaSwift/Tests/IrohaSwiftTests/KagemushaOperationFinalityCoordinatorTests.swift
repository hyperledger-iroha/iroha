import Foundation
import XCTest
@testable import IrohaSwift

final class KagemushaOperationFinalityCoordinatorTests: XCTestCase {
    func testConfigurationRejectsUnboundedAndBusyLoopValues() throws {
        XCTAssertThrowsError(
            try KagemushaOperationFinalityConfiguration(
                maximumPollAttempts: 0,
                pollingIntervalNanoseconds: 1
            )
        ) { error in
            XCTAssertEqual(
                error as? KagemushaOperationFinalityError,
                .invalidConfiguration("maximumPollAttempts")
            )
        }
        XCTAssertThrowsError(
            try KagemushaOperationFinalityConfiguration(
                maximumPollAttempts:
                    KagemushaOperationFinalityConfiguration
                        .maximumSupportedPollAttempts + 1,
                pollingIntervalNanoseconds: 1
            )
        )
        XCTAssertThrowsError(
            try KagemushaOperationFinalityConfiguration(
                maximumPollAttempts: 1,
                pollingIntervalNanoseconds: 0
            )
        )
        XCTAssertThrowsError(
            try KagemushaOperationFinalityConfiguration(
                maximumPollAttempts: 1,
                pollingIntervalNanoseconds:
                    KagemushaOperationFinalityConfiguration
                        .maximumSupportedPollingIntervalNanoseconds + 1
            )
        )
        XCTAssertEqual(
            KagemushaOperationFinalityConfiguration.production.maximumPollAttempts,
            120
        )
    }

    func testTerminalFailureSanitizerRejectsHostileCodeAndBoundsUnicode() {
        let failure = KagemushaOperationTerminalFailure(
            code: " BAD\u{0000}CODE ",
            message: " \u{0000}" + String(repeating: "é", count: 2_000) + "\u{0007} "
        )

        XCTAssertEqual(failure.code, "offline_operation_rejected")
        XCTAssertLessThanOrEqual(
            failure.message.utf8.count,
            KagemushaOperationTerminalFailure.maximumMessageUTF8Bytes
        )
        XCTAssertFalse(
            failure.message.unicodeScalars.contains {
                CharacterSet.controlCharacters.contains($0)
            }
        )
        XCTAssertNotEqual(failure.message.last, "�")
    }

    func testInvalidOperationIDFailsBeforeAnyCallerSideEffect() async throws {
        let harness = Harness(
            operationId: "invalid",
            kind: .redeem,
            steps: []
        )
        do {
            _ = try await harness.run()
            XCTFail("invalid operation id must fail")
        } catch KagemushaOperationError.invalidField(let field) {
            XCTAssertEqual(field, "operation_id")
        }
        XCTAssertEqual(harness.trace, [])
    }

    func testOnlyAuthoritative404AllowsDurableMarkerThenSubmission() async throws {
        for kind in [KagemushaOperationKind.topUp, .redeem] {
            let operationId = id(kind == .topUp ? 0x11 : 0x12)
            let transactionHash = id(kind == .topUp ? 0x21 : 0x22)
            let harness = Harness(
                operationId: operationId,
                kind: kind,
                steps: [
                    .failure(notFound),
                    .status(try pending(operationId, kind, transactionHash)),
                ]
            )
            harness.submitHook = {
                XCTAssertTrue(harness.journal.attempted)
                return try self.reference(operationId, kind, transactionHash)
            }

            do {
                _ = try await harness.run()
                XCTFail("one pending poll must reach the configured deadline")
            } catch KagemushaOperationFinalityError.pollingDeadlineExceeded {
                // Expected.
            }

            XCTAssertEqual(harness.submissionCount, 1)
            XCTAssertEqual(harness.journal.attemptCount, 1)
            XCTAssertEqual(harness.journal.transactionHash, transactionHash)
            XCTAssertEqual(
                Array(harness.trace.prefix(5)),
                ["status", "revalidate", "persist_attempt", "submit", "persist_accept"]
            )
        }
    }

    func testStatusFirstAppliedSkipsReadinessMarkerAndSubmission() async throws {
        let operationId = id(0x31)
        let transactionHash = id(0x32)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [.status(try appliedRedeem(operationId, transactionHash))]
        )

        let resolution = try await harness.run()

        guard case .applied = resolution.status else {
            return XCTFail("expected applied status")
        }
        XCTAssertEqual(harness.submissionCount, 0)
        XCTAssertFalse(harness.journal.attempted)
        XCTAssertEqual(harness.journal.transactionHash, transactionHash)
        XCTAssertEqual(harness.trace, ["status", "persist_observation"])
    }

    func testInitialTransientStatusFailureNeverAuthorizesSubmission() async throws {
        let operationId = id(0x41)
        let transactionHash = id(0x42)
        for initialFailure in [
            ToriiClientError.transport(URLError(.timedOut)),
            ToriiClientError.httpStatus(
                code: 503,
                message: nil,
                rejectCode: "offline_topup_finality_proof_unavailable"
            ),
        ] {
            let harness = Harness(
                operationId: operationId,
                kind: .redeem,
                steps: [
                    .failure(initialFailure),
                    .status(try appliedRedeem(operationId, transactionHash)),
                ]
            )

            let resolution = try await harness.run()

            guard case .applied = resolution.status else {
                return XCTFail("status-only recovery should reach applied")
            }
            XCTAssertEqual(harness.submissionCount, 0)
            XCTAssertFalse(harness.journal.attempted)
            XCTAssertEqual(
                harness.trace,
                ["status", "status", "persist_observation"]
            )
        }
    }

    func testAmbiguousSubmissionIsPolledWithoutSecondPost() async throws {
        let operationId = id(0x51)
        let transactionHash = id(0x52)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [
                .failure(notFound),
                .status(try appliedRedeem(operationId, transactionHash)),
            ]
        )
        harness.submitHook = {
            throw ToriiClientError.transport(
                URLError(.networkConnectionLost)
            )
        }

        let resolution = try await harness.run()

        guard case .applied = resolution.status else {
            return XCTFail("ambiguous POST must resolve through status")
        }
        XCTAssertEqual(harness.submissionCount, 1)
        XCTAssertEqual(harness.journal.attemptCount, 1)
        XCTAssertEqual(
            harness.trace,
            [
                "status", "revalidate", "persist_attempt", "submit",
                "status", "persist_observation",
            ]
        )
    }

    func testExplicitHTTPSubmissionFailureDoesNotPoll() async throws {
        let operationId = id(0x61)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [.failure(notFound)]
        )
        harness.submitHook = {
            throw ToriiClientError.httpStatus(
                code: 422,
                message: "rejected",
                rejectCode: "invalid_request"
            )
        }

        do {
            _ = try await harness.run()
            XCTFail("explicit HTTP rejection must escape")
        } catch ToriiClientError.httpStatus(let code, _, _) {
            XCTAssertEqual(code, 422)
        }
        XCTAssertEqual(harness.submissionCount, 1)
        XCTAssertEqual(
            harness.trace,
            ["status", "revalidate", "persist_attempt", "submit"]
        )
    }

    func testSubstitutedAcceptedReferenceFailsBeforeAcceptanceOrPolling() async throws {
        let operationId = id(0x71)
        let otherOperationId = id(0x72)
        let transactionHash = id(0x73)
        let harness = Harness(
            operationId: operationId,
            kind: .topUp,
            steps: [.failure(notFound)]
        )
        harness.submitHook = {
            try self.reference(otherOperationId, .topUp, transactionHash)
        }

        do {
            _ = try await harness.run()
            XCTFail("substituted reference must fail continuity")
        } catch KagemushaOperationFinalityError.continuityViolation(let field) {
            XCTAssertEqual(field, "accepted operation reference")
        }
        XCTAssertNil(harness.journal.transactionHash)
        XCTAssertEqual(
            harness.trace,
            ["status", "revalidate", "persist_attempt", "submit"]
        )
    }

    func testTransactionHashSubstitutionFailsBeforeSecondPersistence() async throws {
        let operationId = id(0x81)
        let firstHash = id(0x82)
        let substitutedHash = id(0x83)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [
                .status(try pending(operationId, .redeem, firstHash)),
                .status(try appliedRedeem(operationId, substitutedHash)),
            ]
        )

        do {
            _ = try await harness.run()
            XCTFail("transaction hash substitution must fail")
        } catch KagemushaOperationFinalityError.continuityViolation(let field) {
            XCTAssertEqual(field, "transaction hash")
        }
        XCTAssertEqual(harness.journal.transactionHash, firstHash)
        XCTAssertEqual(
            harness.trace,
            ["status", "persist_observation", "status"]
        )
    }

    func testWrongStatusKindFailsWithoutPersistence() async throws {
        let operationId = id(0x91)
        let harness = Harness(
            operationId: operationId,
            kind: .topUp,
            steps: [
                .status(try pending(operationId, .redeem, id(0x92))),
            ]
        )

        do {
            _ = try await harness.run()
            XCTFail("wrong kind must fail")
        } catch KagemushaOperationFinalityError.continuityViolation(let field) {
            XCTAssertEqual(field, "pending identity or kind")
        }
        XCTAssertEqual(harness.trace, ["status"])
        XCTAssertNil(harness.journal.transactionHash)
    }

    func testRejectedStatusIsBoundedPersistedThenSurfaced() async throws {
        let operationId = id(0xa1)
        let transactionHash = id(0xa2)
        let oversizedMessage = String(repeating: "é", count: 2_000)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [
                .status(
                    try rejected(
                        operationId,
                        .redeem,
                        transactionHash,
                        message: oversizedMessage
                    )
                ),
            ]
        )

        do {
            _ = try await harness.run()
            XCTFail("terminal rejection must throw")
        } catch KagemushaOperationFinalityError.rejected(let failure) {
            XCTAssertEqual(failure.code, "offline_operation_rejected")
            XCTAssertLessThanOrEqual(
                failure.message.utf8.count,
                KagemushaOperationTerminalFailure.maximumMessageUTF8Bytes
            )
            XCTAssertTrue(failure.message.isEmpty == false)
        }
        XCTAssertTrue(harness.journal.rejected)
        XCTAssertEqual(harness.journal.transactionHash, transactionHash)
        XCTAssertEqual(
            harness.trace,
            ["status", "persist_observation", "persist_rejection"]
        )
    }

    func testPollingIsExactlyBoundedAndSleepsOnlyBetweenAttempts() async throws {
        let operationId = id(0xb1)
        let transactionHash = id(0xb2)
        let status = try pending(operationId, .redeem, transactionHash)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [.status(status), .status(status), .status(status), .status(status)]
        )
        harness.configuration = try .init(
            maximumPollAttempts: 3,
            pollingIntervalNanoseconds: 7
        )

        do {
            _ = try await harness.run()
            XCTFail("pending operation must time out")
        } catch KagemushaOperationFinalityError.pollingDeadlineExceeded {
            // Expected.
        }
        XCTAssertEqual(harness.statusFetchCount, 4)
        XCTAssertEqual(harness.sleepValues, [7, 7])
        XCTAssertEqual(
            harness.trace.filter { $0 == "persist_observation" }.count,
            4
        )
    }

    func testCancellationDuringAttemptPersistencePreventsPost() async throws {
        let operationId = id(0xc1)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [.failure(notFound)]
        )
        harness.cancelWhileMarkingAttempt = true

        do {
            _ = try await harness.run()
            XCTFail("cancelled task must stop before POST")
        } catch is CancellationError {
            // Expected.
        }
        XCTAssertTrue(harness.journal.attempted)
        XCTAssertEqual(harness.submissionCount, 0)
        XCTAssertEqual(
            harness.trace,
            ["status", "revalidate", "persist_attempt"]
        )
    }

    func testAcceptancePersistenceErrorsAreNeverMisclassifiedAsTransportAmbiguity() async throws {
        let operationId = id(0xd1)
        let transactionHash = id(0xd2)
        let harness = Harness(
            operationId: operationId,
            kind: .redeem,
            steps: [
                .failure(notFound),
                .status(try appliedRedeem(operationId, transactionHash)),
            ]
        )
        harness.submitHook = {
            try self.reference(operationId, .redeem, transactionHash)
        }
        harness.acceptanceError = ToriiClientError.transport(
            URLError(.cannotWriteToFile)
        )

        do {
            _ = try await harness.run()
            XCTFail("persistence failure must escape without polling")
        } catch ToriiClientError.transport {
            // Expected.
        }
        XCTAssertEqual(harness.statusFetchCount, 1)
        XCTAssertEqual(harness.submissionCount, 1)
        XCTAssertEqual(
            harness.trace,
            ["status", "revalidate", "persist_attempt", "submit", "persist_accept"]
        )
    }

    func testFailureClassifiersRemainFailClosed() {
        XCTAssertTrue(
            KagemushaOperationFinalityCoordinator.statusResourceIsMissing(
                after: notFound
            )
        )
        XCTAssertFalse(
            KagemushaOperationFinalityCoordinator.statusResourceIsMissing(
                after: ToriiClientError.transport(URLError(.timedOut))
            )
        )
        XCTAssertTrue(
            KagemushaOperationFinalityCoordinator.submissionMayHaveBeenAccepted(
                after: KagemushaOperationError.invalidNoritoArchive
            )
        )
        XCTAssertTrue(
            KagemushaOperationFinalityCoordinator.submissionMayHaveBeenAccepted(
                after: ToriiClientError.invalidPayload("malformed 202")
            )
        )
        XCTAssertFalse(
            KagemushaOperationFinalityCoordinator.submissionMayHaveBeenAccepted(
                after: ToriiClientError.httpStatus(
                    code: 500,
                    message: nil,
                    rejectCode: nil
                )
            )
        )
        XCTAssertFalse(
            KagemushaOperationFinalityCoordinator.submissionMayHaveBeenAccepted(
                after: CancellationError()
            )
        )
        XCTAssertTrue(
            KagemushaOperationFinalityCoordinator.statusFailureIsRetryable(
                ToriiClientError.transport(URLError(.networkConnectionLost))
            )
        )
        XCTAssertTrue(
            KagemushaOperationFinalityCoordinator.statusFailureIsRetryable(
                ToriiClientError.httpStatus(
                    code: 503,
                    message: nil,
                    rejectCode: "offline_topup_finality_proof_unavailable"
                )
            )
        )
        XCTAssertFalse(
            KagemushaOperationFinalityCoordinator.statusFailureIsRetryable(
                ToriiClientError.httpStatus(
                    code: 503,
                    message: nil,
                    rejectCode: "different_code"
                )
            )
        )
        XCTAssertFalse(
            KagemushaOperationFinalityCoordinator.statusFailureIsRetryable(
                ToriiClientError.invalidPayload("hostile status")
            )
        )
    }

    private var notFound: ToriiClientError {
        .httpStatus(code: 404, message: "missing", rejectCode: nil)
    }

    private func id(_ byte: UInt8) -> String {
        String(repeating: String(format: "%02x", byte), count: 32)
    }

    private func pending(
        _ operationId: String,
        _ kind: KagemushaOperationKind,
        _ transactionHash: String
    ) throws -> KagemushaOperationStatus {
        .pending(
            try .init(
                operationId: operationId,
                kind: kind,
                transactionHash: transactionHash,
                submittedAtMs: 1
            )
        )
    }

    private func appliedRedeem(
        _ operationId: String,
        _ transactionHash: String
    ) throws -> KagemushaOperationStatus {
        .applied(
            try .init(
                operationId: operationId,
                result: .redeem(
                    try .init(
                        transactionHash: transactionHash,
                        finalizedBlockHeight: 1,
                        serverTimeMs: 1
                    )
                )
            )
        )
    }

    private func rejected(
        _ operationId: String,
        _ kind: KagemushaOperationKind,
        _ transactionHash: String,
        message: String = "Rejected by policy."
    ) throws -> KagemushaOperationStatus {
        .rejected(
            try .init(
                operationId: operationId,
                kind: kind,
                transactionHash: transactionHash,
                error: try .init(
                    code: "offline_operation_rejected",
                    message: message
                )
            )
        )
    }

    private func reference(
        _ operationId: String,
        _ kind: KagemushaOperationKind,
        _ transactionHash: String
    ) throws -> KagemushaOperationReference {
        try .init(
            operationId: operationId,
            kind: kind,
            state: .pending,
            transactionHash: transactionHash,
            statusUri: "/v1/offline/operations/\(operationId)",
            submittedAtMs: 1
        )
    }
}

private enum FinalityStatusStep {
    case status(KagemushaOperationStatus)
    case failure(Error)
}

private struct FinalityJournal: Equatable {
    var attempted = false
    var attemptCount = 0
    var transactionHash: String?
    var rejected = false
}

private final class Harness {
    let operationId: String
    let kind: KagemushaOperationKind
    var steps: [FinalityStatusStep]
    var journal = FinalityJournal()
    var trace: [String] = []
    var statusFetchCount = 0
    var submissionCount = 0
    var sleepValues: [UInt64] = []
    var configuration = try! KagemushaOperationFinalityConfiguration(
        maximumPollAttempts: 1,
        pollingIntervalNanoseconds: 1
    )
    var cancelWhileMarkingAttempt = false
    var acceptanceError: Error?
    var submitHook: (() async throws -> KagemushaOperationReference)?

    init(
        operationId: String,
        kind: KagemushaOperationKind,
        steps: [FinalityStatusStep]
    ) {
        self.operationId = operationId
        self.kind = kind
        self.steps = steps
    }

    func run() async throws -> KagemushaOperationFinalityResolution<FinalityJournal> {
        try await KagemushaOperationFinalityCoordinator.resolve(
            operationId: operationId,
            expectedKind: kind,
            initialState: journal,
            configuration: configuration,
            sleep: { value in
                self.trace.append("sleep")
                self.sleepValues.append(value)
            },
            fetchStatus: { _ in
                self.trace.append("status")
                self.statusFetchCount += 1
                guard !self.steps.isEmpty else {
                    throw FinalityHarnessError.exhaustedStatusScript
                }
                switch self.steps.removeFirst() {
                case let .status(status): return status
                case let .failure(error): throw error
                }
            },
            revalidateBeforeSubmission: {
                self.trace.append("revalidate")
            },
            markSubmissionAttempt: { state in
                self.trace.append("persist_attempt")
                var state = state
                state.attempted = true
                state.attemptCount += 1
                self.journal = state
                if self.cancelWhileMarkingAttempt {
                    withUnsafeCurrentTask { $0?.cancel() }
                }
                return state
            },
            submit: {
                self.trace.append("submit")
                self.submissionCount += 1
                guard let submitHook = self.submitHook else {
                    throw FinalityHarnessError.unexpectedSubmission
                }
                return try await submitHook()
            },
            recordAcceptance: { reference, state in
                self.trace.append("persist_accept")
                if let acceptanceError = self.acceptanceError {
                    throw acceptanceError
                }
                let state = try self.record(
                    reference.transactionHash,
                    in: state
                )
                self.journal = state
                return state
            },
            recordObservation: { transactionHash, _, state in
                self.trace.append("persist_observation")
                let state = try self.record(transactionHash, in: state)
                self.journal = state
                return state
            },
            recordRejection: { transactionHash, _, state in
                self.trace.append("persist_rejection")
                var state = try self.record(transactionHash, in: state)
                state.rejected = true
                self.journal = state
                return state
            }
        )
    }

    private func record(
        _ transactionHash: String,
        in state: FinalityJournal
    ) throws -> FinalityJournal {
        var state = state
        if let previous = state.transactionHash,
           previous != transactionHash {
            throw KagemushaOperationFinalityError.continuityViolation(
                "durable transaction hash"
            )
        }
        state.transactionHash = transactionHash
        return state
    }
}

private enum FinalityHarnessError: Error {
    case exhaustedStatusScript
    case unexpectedSubmission
}
