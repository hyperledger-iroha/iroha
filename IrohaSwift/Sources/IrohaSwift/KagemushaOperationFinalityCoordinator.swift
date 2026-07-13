import Foundation

/// Bounded, presentation-safe terminal failure returned by a canonical
/// Kagemusha operation status resource.
public struct KagemushaOperationTerminalFailure: Equatable, Sendable {
    public static let maximumCodeUTF8Bytes = 64
    public static let maximumMessageUTF8Bytes = 1_024

    public let code: String
    public let message: String

    public init(code: String, message: String) {
        let boundedCode = Self.boundedText(
            code,
            maximumUTF8Bytes: Self.maximumCodeUTF8Bytes,
            allowNewline: false
        )
        let canonicalMessage = Self.boundedText(
            message,
            maximumUTF8Bytes: Self.maximumMessageUTF8Bytes,
            allowNewline: true
        )
        self.code = Self.isStableCode(boundedCode)
            ? boundedCode
            : "offline_operation_rejected"
        self.message = canonicalMessage.isEmpty
            ? "Torii rejected the Kagemusha operation."
            : canonicalMessage
    }

    private static func boundedText(
        _ value: String,
        maximumUTF8Bytes: Int,
        allowNewline: Bool
    ) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        var output = String.UnicodeScalarView()
        var byteCount = 0
        for scalar in trimmed.unicodeScalars {
            if CharacterSet.controlCharacters.contains(scalar),
               !(allowNewline && scalar.value == 0x0a) {
                continue
            }
            let scalarByteCount = String(scalar).utf8.count
            guard scalarByteCount <= maximumUTF8Bytes - byteCount else { break }
            output.append(scalar)
            byteCount += scalarByteCount
        }
        return String(output).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func isStableCode(_ value: String) -> Bool {
        let bytes = Array(value.utf8)
        guard (1...maximumCodeUTF8Bytes).contains(bytes.count),
              let first = bytes.first,
              isLowercaseLetter(first) || isDigit(first) else {
            return false
        }
        return bytes.allSatisfy {
            isLowercaseLetter($0) || isDigit($0) || $0 == UInt8(ascii: "_")
        }
    }

    private static func isDigit(_ byte: UInt8) -> Bool {
        byte >= UInt8(ascii: "0") && byte <= UInt8(ascii: "9")
    }

    private static func isLowercaseLetter(_ byte: UInt8) -> Bool {
        byte >= UInt8(ascii: "a") && byte <= UInt8(ascii: "z")
    }
}

public enum KagemushaOperationFinalityError: Error, Equatable, Sendable {
    case invalidConfiguration(String)
    case continuityViolation(String)
    case pollingDeadlineExceeded
    case rejected(KagemushaOperationTerminalFailure)
}

extension KagemushaOperationFinalityError: LocalizedError {
    public var errorDescription: String? {
        switch self {
        case let .invalidConfiguration(field):
            return "Invalid Kagemusha finality configuration: \(field)."
        case let .continuityViolation(field):
            return "Kagemusha operation continuity validation failed: \(field)."
        case .pollingDeadlineExceeded:
            return "The Kagemusha operation did not reach a terminal result before the polling deadline."
        case let .rejected(failure):
            return "\(failure.code): \(failure.message)"
        }
    }
}

/// Poll bounds for ``KagemushaOperationFinalityCoordinator``. The upper
/// limits prevent hostile or accidentally unbounded configuration from
/// turning one operation into an effectively permanent task.
public struct KagemushaOperationFinalityConfiguration: Equatable, Sendable {
    public static let maximumSupportedPollAttempts = 10_000
    public static let maximumSupportedPollingIntervalNanoseconds: UInt64 =
        60_000_000_000

    public static let production = KagemushaOperationFinalityConfiguration(
        validatedMaximumPollAttempts: 120,
        validatedPollingIntervalNanoseconds: 250_000_000
    )

    private init(
        validatedMaximumPollAttempts: Int,
        validatedPollingIntervalNanoseconds: UInt64
    ) {
        self.maximumPollAttempts = validatedMaximumPollAttempts
        self.pollingIntervalNanoseconds = validatedPollingIntervalNanoseconds
    }

    public let maximumPollAttempts: Int
    public let pollingIntervalNanoseconds: UInt64

    public init(
        maximumPollAttempts: Int,
        pollingIntervalNanoseconds: UInt64
    ) throws {
        guard (1...Self.maximumSupportedPollAttempts).contains(maximumPollAttempts) else {
            throw KagemushaOperationFinalityError.invalidConfiguration(
                "maximumPollAttempts"
            )
        }
        guard pollingIntervalNanoseconds > 0,
              pollingIntervalNanoseconds
                <= Self.maximumSupportedPollingIntervalNanoseconds else {
            throw KagemushaOperationFinalityError.invalidConfiguration(
                "pollingIntervalNanoseconds"
            )
        }
        self.maximumPollAttempts = maximumPollAttempts
        self.pollingIntervalNanoseconds = pollingIntervalNanoseconds
    }
}

/// The authoritative terminal result paired with the caller's latest durable
/// state. The SDK never creates a competing journal or artifact store.
public struct KagemushaOperationFinalityResolution<State> {
    public let status: KagemushaOperationStatus
    public let state: State

    public init(status: KagemushaOperationStatus, state: State) {
        self.status = status
        self.state = state
    }
}

/// Status-first, idempotent sequencing for the sole first-release Kagemusha
/// top-up and redemption APIs.
///
/// Callers retain ownership of durable state through the persistence closures.
/// A submission is permitted only after the canonical status resource returns
/// an authoritative HTTP 404, readiness has been revalidated, and the exact
/// operation's attempt marker has been persisted. Ambiguous POST responses are
/// resolved exclusively through the status resource.
public enum KagemushaOperationFinalityCoordinator {
    public typealias Sleeper = (_ nanoseconds: UInt64) async throws -> Void

    public static func resolve<State>(
        operationId: String,
        expectedKind: KagemushaOperationKind,
        initialState: State,
        configuration: KagemushaOperationFinalityConfiguration = .production,
        sleep: @escaping Sleeper = { nanoseconds in
            try await Task.sleep(nanoseconds: nanoseconds)
        },
        fetchStatus: (_ operationId: String) async throws
            -> KagemushaOperationStatus,
        revalidateBeforeSubmission: () async throws -> Void,
        markSubmissionAttempt: (State) throws -> State,
        submit: () async throws -> KagemushaOperationReference,
        recordAcceptance: (KagemushaOperationReference, State) throws -> State,
        recordObservation: (
            _ transactionHash: String,
            _ submittedAtMs: UInt64?,
            _ state: State
        ) throws -> State,
        recordRejection: (
            _ transactionHash: String,
            _ failure: KagemushaOperationTerminalFailure,
            _ state: State
        ) throws -> State
    ) async throws -> KagemushaOperationFinalityResolution<State> {
        // Validate the operation identifier before any caller-owned side effect.
        _ = try KagemushaToriiAPI.operationPath(operationId)

        var state = initialState
        var boundTransactionHash: String?
        var maySubmit = false

        try Task.checkCancellation()
        let initialStatus: KagemushaOperationStatus?
        do {
            initialStatus = try await fetchStatus(operationId)
        } catch {
            if statusResourceIsMissing(after: error) {
                initialStatus = nil
                maySubmit = true
            } else if statusFailureIsRetryable(error) {
                // A transient initial GET can never authorize a POST. Continue
                // with bounded status-only polling instead.
                initialStatus = nil
                maySubmit = false
            } else {
                throw error
            }
        }

        if let initialStatus {
            switch try observe(
                initialStatus,
                operationId: operationId,
                expectedKind: expectedKind,
                state: state,
                boundTransactionHash: &boundTransactionHash,
                recordObservation: recordObservation,
                recordRejection: recordRejection
            ) {
            case let .applied(resolution):
                return resolution
            case let .pending(observedState):
                state = observedState
            }
        }

        if maySubmit {
            try Task.checkCancellation()
            try await revalidateBeforeSubmission()
            try Task.checkCancellation()
            state = try markSubmissionAttempt(state)
            // If cancellation arrived during durable persistence, leave the
            // marker replayable and do not begin network submission.
            try Task.checkCancellation()
            let reference: KagemushaOperationReference?
            do {
                reference = try await submit()
            } catch {
                guard submissionMayHaveBeenAccepted(after: error) else {
                    throw error
                }
                reference = nil
                // The durable attempt marker protects byte-identical replay.
                // Do not issue a second POST in this invocation.
            }
            if let reference {
                try validate(
                    reference,
                    operationId: operationId,
                    expectedKind: expectedKind
                )
                try bind(
                    reference.transactionHash,
                    to: &boundTransactionHash
                )
                state = try recordAcceptance(reference, state)
            }
        }

        for poll in 0..<configuration.maximumPollAttempts {
            try Task.checkCancellation()
            let status: KagemushaOperationStatus
            do {
                status = try await fetchStatus(operationId)
            } catch {
                guard statusFailureIsRetryable(error) else { throw error }
                if poll < configuration.maximumPollAttempts - 1 {
                    try await sleep(configuration.pollingIntervalNanoseconds)
                }
                continue
            }

            switch try observe(
                status,
                operationId: operationId,
                expectedKind: expectedKind,
                state: state,
                boundTransactionHash: &boundTransactionHash,
                recordObservation: recordObservation,
                recordRejection: recordRejection
            ) {
            case let .applied(resolution):
                return resolution
            case let .pending(observedState):
                state = observedState
                if poll < configuration.maximumPollAttempts - 1 {
                    try await sleep(configuration.pollingIntervalNanoseconds)
                }
            }
        }

        throw KagemushaOperationFinalityError.pollingDeadlineExceeded
    }

    /// True only when Torii authoritatively reports that the canonical status
    /// resource does not exist. No transport or decoding failure is treated as
    /// proof of absence.
    public static func statusResourceIsMissing(after error: Error) -> Bool {
        guard let toriiError = error as? ToriiClientError else { return false }
        if case .httpStatus(code: 404, _, _) = toriiError { return true }
        return false
    }

    /// Whether a POST failure happened after acceptance may already have
    /// occurred and therefore must be reconciled by status polling.
    public static func submissionMayHaveBeenAccepted(after error: Error) -> Bool {
        if error is CancellationError { return false }
        if error is KagemushaOperationError { return true }
        guard let toriiError = error as? ToriiClientError else { return false }
        switch toriiError {
        case .transport, .invalidResponse, .emptyBody, .decoding, .invalidPayload:
            return true
        case .invalidURL, .httpStatus, .stream, .dataModelMismatch,
             .transactionSchemaMismatch:
            return false
        }
    }

    /// Retry policy for the idempotent operation status resource. The only
    /// retriable HTTP response is the narrow top-up sidecar promotion signal.
    public static func statusFailureIsRetryable(_ error: Error) -> Bool {
        if error is CancellationError { return false }
        guard let toriiError = error as? ToriiClientError else { return false }
        switch toriiError {
        case .transport:
            return true
        case let .httpStatus(code, _, rejectCode):
            return code == 503
                && rejectCode == "offline_topup_finality_proof_unavailable"
        case .invalidURL, .invalidResponse, .emptyBody, .decoding,
             .invalidPayload, .stream, .dataModelMismatch,
             .transactionSchemaMismatch:
            return false
        }
    }

    private enum Observation<State> {
        case pending(State)
        case applied(KagemushaOperationFinalityResolution<State>)
    }

    private static func observe<State>(
        _ status: KagemushaOperationStatus,
        operationId: String,
        expectedKind: KagemushaOperationKind,
        state: State,
        boundTransactionHash: inout String?,
        recordObservation: (
            _ transactionHash: String,
            _ submittedAtMs: UInt64?,
            _ state: State
        ) throws -> State,
        recordRejection: (
            _ transactionHash: String,
            _ failure: KagemushaOperationTerminalFailure,
            _ state: State
        ) throws -> State
    ) throws -> Observation<State> {
        switch status {
        case let .pending(pending):
            guard pending.operationId == operationId,
                  pending.kind == expectedKind else {
                throw KagemushaOperationFinalityError.continuityViolation(
                    "pending identity or kind"
                )
            }
            try bind(pending.transactionHash, to: &boundTransactionHash)
            return .pending(
                try recordObservation(
                    pending.transactionHash,
                    pending.submittedAtMs,
                    state
                )
            )

        case let .applied(applied):
            guard applied.operationId == operationId else {
                throw KagemushaOperationFinalityError.continuityViolation(
                    "applied operation identity"
                )
            }
            let transactionHash: String
            switch (expectedKind, applied.result) {
            case let (.topUp, .topUp(result)):
                transactionHash = result.transactionHash
            case let (.redeem, .redeem(result)):
                transactionHash = result.transactionHash
            default:
                throw KagemushaOperationFinalityError.continuityViolation(
                    "applied operation kind"
                )
            }
            try bind(transactionHash, to: &boundTransactionHash)
            let observedState = try recordObservation(
                transactionHash,
                nil,
                state
            )
            return .applied(
                KagemushaOperationFinalityResolution(
                    status: status,
                    state: observedState
                )
            )

        case let .rejected(rejected):
            guard rejected.operationId == operationId,
                  rejected.kind == expectedKind else {
                throw KagemushaOperationFinalityError.continuityViolation(
                    "rejected identity or kind"
                )
            }
            try bind(rejected.transactionHash, to: &boundTransactionHash)
            let observedState = try recordObservation(
                rejected.transactionHash,
                nil,
                state
            )
            let failure = KagemushaOperationTerminalFailure(
                code: rejected.error.code,
                message: rejected.error.message
            )
            _ = try recordRejection(
                rejected.transactionHash,
                failure,
                observedState
            )
            throw KagemushaOperationFinalityError.rejected(failure)
        }
    }

    private static func validate(
        _ reference: KagemushaOperationReference,
        operationId: String,
        expectedKind: KagemushaOperationKind
    ) throws {
        let expectedStatusURI = try KagemushaToriiAPI.operationPath(operationId)
        guard reference.operationId == operationId,
              reference.kind == expectedKind,
              reference.state == .pending,
              reference.statusUri == expectedStatusURI else {
            throw KagemushaOperationFinalityError.continuityViolation(
                "accepted operation reference"
            )
        }
    }

    private static func bind(
        _ transactionHash: String,
        to boundTransactionHash: inout String?
    ) throws {
        if let boundTransactionHash,
           boundTransactionHash != transactionHash {
            throw KagemushaOperationFinalityError.continuityViolation(
                "transaction hash"
            )
        }
        boundTransactionHash = transactionHash
    }
}
