import Foundation

public let NexusSignatureAlgorithmEd25519 = "ed25519"

public struct NexusAppError: Error, LocalizedError, Equatable {
    /// What the facade knows about this transfer when it returns an error.
    public enum SubmissionState: Equatable, Sendable {
        /// The facade did not call the submitter.
        case notSubmitted
        /// The submitter was called but a matching acknowledgement was not established.
        case unknown(transactionHashHex: String)
        /// The submitter acknowledged the transaction before the status wait failed.
        case submitted(transactionHashHex: String)
    }

    public let code: String
    public let message: String
    /// Reconcile the local hash through pipeline status before retrying a dispatched transfer.
    public let submissionState: SubmissionState

    public init(code: String, message: String, submissionState: SubmissionState = .notSubmitted) {
        self.code = code
        self.message = message
        self.submissionState = submissionState
    }

    public var errorDescription: String? { message }
}

public struct NexusAppConfig: Sendable {
    public let networkId: NetworkId
    public let accountChainDiscriminant: UInt16
    public let appId: String?
    public let relayURL: URL?
    public let node: URL?
    public let authority: String?
    public let signingPublicKey: Data?
    public let appMetadata: [String: String]

    public init(networkId: NetworkId,
                accountChainDiscriminant: UInt16,
                appId: String? = nil,
                relayURL: URL? = nil,
                node: URL? = nil,
                authority: String? = nil,
                signingPublicKey: Data? = nil,
                appMetadata: [String: String] = [:]) {
        self.networkId = networkId
        self.accountChainDiscriminant = accountChainDiscriminant
        self.appId = appId
        self.relayURL = relayURL
        self.node = node
        self.authority = authority
        self.signingPublicKey = signingPublicKey
        self.appMetadata = appMetadata
    }
}

public struct NexusConnectOptions: Sendable {
    public let scopes: Set<String>
    public let walletURIBase: URL?
    public let node: URL?
    public let metadata: [String: String]
    public let sessionID: String?

    public init(scopes: Set<String> = [],
                walletURIBase: URL? = nil,
                node: URL? = nil,
                metadata: [String: String] = [:],
                sessionID: String? = nil) {
        self.scopes = scopes
        self.walletURIBase = walletURIBase
        self.node = node
        self.metadata = metadata
        self.sessionID = sessionID
    }
}

public struct NexusConnectSession: Sendable {
    public let sessionID: String
    public let walletLaunchURI: URL
    public let appId: String?
    public let relayURL: URL?
    public let node: URL?
    public let approvedAccount: String?
    public let signingPublicKey: Data?
    public let metadata: [String: String]

    public init(sessionID: String,
                walletLaunchURI: URL,
                appId: String? = nil,
                relayURL: URL? = nil,
                node: URL? = nil,
                approvedAccount: String? = nil,
                signingPublicKey: Data? = nil,
                metadata: [String: String] = [:]) {
        self.sessionID = sessionID
        self.walletLaunchURI = walletLaunchURI
        self.appId = appId
        self.relayURL = relayURL
        self.node = node
        self.approvedAccount = approvedAccount
        self.signingPublicKey = signingPublicKey
        self.metadata = metadata
    }

    public func withApproval(account: String, signingPublicKey: Data) -> NexusConnectSession {
        NexusConnectSession(sessionID: sessionID,
                            walletLaunchURI: walletLaunchURI,
                            appId: appId,
                            relayURL: relayURL,
                            node: node,
                            approvedAccount: account,
                            signingPublicKey: signingPublicKey,
                            metadata: metadata)
    }
}

/// Wallet approval result. Transports leave `session` nil; the facade supplies its caller copy.
public struct NexusApprovedAccount: Sendable {
    public let accountID: String
    public let signingPublicKey: Data?
    public let session: NexusConnectSession?

    public init(accountID: String,
                signingPublicKey: Data? = nil,
                session: NexusConnectSession? = nil) {
        self.accountID = accountID
        self.signingPublicKey = signingPublicKey
        self.session = session
    }
}

public struct NexusTransferInput: Sendable {
    public let sourceAssetID: String
    public let quantity: String
    public let destinationAccountID: String
    public let feePayment: FeePaymentIntent
    public let authority: String?
    public let signingPublicKey: Data?
    /// The draft records the current Unix time in milliseconds when omitted.
    public let creationTimeMs: UInt64?
    /// A missing lifetime selects the transaction builder default of 100 seconds.
    public let ttlMs: UInt64?
    /// Optional nonce. A supplied value must be positive.
    public let nonce: UInt32?
    public let metadata: [String: String]

    public init(sourceAssetID: String,
                quantity: String,
                destinationAccountID: String,
                feePayment: FeePaymentIntent,
                authority: String? = nil,
                signingPublicKey: Data? = nil,
                creationTimeMs: UInt64? = nil,
                ttlMs: UInt64? = nil,
                nonce: UInt32? = nil,
                metadata: [String: String] = [:]) {
        self.sourceAssetID = sourceAssetID
        self.quantity = quantity
        self.destinationAccountID = destinationAccountID
        self.feePayment = feePayment
        self.authority = authority
        self.signingPublicKey = signingPublicKey
        self.creationTimeMs = creationTimeMs
        self.ttlMs = ttlMs
        self.nonce = nonce
        self.metadata = metadata
    }

    public func with(authority: String, signingPublicKey: Data) -> NexusTransferInput {
        NexusTransferInput(sourceAssetID: sourceAssetID,
                           quantity: quantity,
                           destinationAccountID: destinationAccountID,
                           feePayment: feePayment,
                           authority: authority,
                           signingPublicKey: signingPublicKey,
                           creationTimeMs: creationTimeMs,
                           ttlMs: ttlMs,
                           nonce: nonce,
                           metadata: metadata)
    }

    /// Resolve the clock once per draft and match the Rust builder's lifetime.
    fileprivate func resolvedTiming() throws -> (creationTimeMs: UInt64, ttlMs: UInt64, nonce: UInt32?) {
        let lifetime = ttlMs ?? 100_000
        guard lifetime > 0 else {
            throw NexusAppError(code: "invalid_ttl", message: "Transfer ttlMs must be positive.")
        }
        guard nonce != 0 else {
            throw NexusAppError(code: "invalid_nonce", message: "Transfer nonce must be positive when supplied.")
        }
        let timestamp = creationTimeMs ?? UInt64((Date().timeIntervalSince1970 * 1_000).rounded())
        return (timestamp, lifetime, nonce)
    }
}

public struct NexusSignableTransaction: Sendable {
    public let payloadBytes: Data
    public let payloadHashHex: String
    public let authority: String
    public let signingPublicKey: Data
    public let signatureAlgorithm: String

    public init(payloadBytes: Data,
                payloadHashHex: String,
                authority: String,
                signingPublicKey: Data,
                signatureAlgorithm: String) {
        self.payloadBytes = payloadBytes
        self.payloadHashHex = payloadHashHex
        self.authority = authority
        self.signingPublicKey = signingPublicKey
        self.signatureAlgorithm = signatureAlgorithm
    }
}

public struct NexusTransferDraft: Sendable {
    public let input: NexusTransferInput
    public let signable: NexusSignableTransaction

    public init(input: NexusTransferInput, signable: NexusSignableTransaction) {
        self.input = input
        self.signable = signable
    }
}

public struct NexusWalletSignature: Sendable {
    public let signature: Data
    public let algorithm: String

    public init(signature: Data, algorithm: String) {
        self.signature = signature
        self.algorithm = algorithm
    }
}

public struct NexusFinalizeOptions: Sendable {
    public let waitForFinalStatus: Bool
    /// Checked before requesting a signature or submitting when a final status is requested.
    /// The wait starts after submission. Zero leaves it without a time limit.
    public let pipelineStatusPollOptions: PipelineStatusPollOptions

    public init(waitForFinalStatus: Bool = true,
                pipelineStatusPollOptions: PipelineStatusPollOptions = .default) {
        self.waitForFinalStatus = waitForFinalStatus
        self.pipelineStatusPollOptions = pipelineStatusPollOptions
    }

    fileprivate func validateForSubmission() throws {
        guard waitForFinalStatus else { return }
        do {
            try pipelineStatusPollOptions.validate()
        } catch ToriiClientError.invalidPayload(let reason) {
            throw NexusAppError(code: "status_wait_failed", message: reason)
        }
    }
}

public struct NexusTransferReceipt: Sendable {
    public let transactionHashHex: String
    public let signedTransaction: SignedTransactionEnvelope
    public let submission: ToriiSubmitTransactionResponse?
    public let finalStatus: String?

    public init(transactionHashHex: String,
                signedTransaction: SignedTransactionEnvelope,
                submission: ToriiSubmitTransactionResponse?,
                finalStatus: String?) {
        self.transactionHashHex = transactionHashHex
        self.signedTransaction = signedTransaction
        self.submission = submission
        self.finalStatus = finalStatus
    }
}

public protocol NexusConnectTransport: AnyObject {
    func startConnect(options: NexusConnectOptions, config: NexusAppConfig) async throws -> NexusConnectSession
    func awaitApproval(session: NexusConnectSession, config: NexusAppConfig) async throws -> NexusApprovedAccount
    func requestSignature(session: NexusConnectSession,
                          signable: NexusSignableTransaction,
                          config: NexusAppConfig) async throws -> NexusWalletSignature
}

public protocol NexusTransactionCodec: Sendable {
    func buildTransferPayload(input: NexusTransferInput,
                              config: NexusAppConfig,
                              authority: String) throws -> Data
    func finalizeSignedTransaction(signable: NexusSignableTransaction,
                                   signature: NexusWalletSignature) throws -> SignedTransactionEnvelope
}

public protocol NexusToriiSubmitting: AnyObject, Sendable {
    /// Return nil for a successful minimal acknowledgement. An ordinary receipt
    /// must bind both the entrypoint and signed transaction to the local hash.
    /// Cancellation after dispatch leaves the outcome unknown until reconciled.
    func submitNexusTransaction(_ envelope: SignedTransactionEnvelope) async throws -> ToriiSubmitTransactionResponse?
    /// Cooperate with task cancellation so the caller can stop an in-flight read at the deadline.
    func waitForNexusTransactionStatus(hashHex: String,
                                       options: PipelineStatusPollOptions) async throws -> String
}

private extension NexusToriiSubmitting {
    func waitForResponse<Value: Sendable>(
        deadline: DispatchTime = .distantFuture,
        operation: @escaping @Sendable () async throws -> Value
    ) async throws -> Value? {
        try Task.checkCancellation()
        // Joining a task group would block the caller if a custom transport ignored cancellation.
        // The first result closes the stream, so a late response cannot publish a receipt.
        let (results, continuation) = AsyncThrowingStream<Value, Error>.makeStream()
        // Do not start a POST before the caller's cancellation handler is installed.
        let (start, permit) = AsyncStream<Void>.makeStream()
        let waiter = Task {
            do {
                var pending = start.makeAsyncIterator()
                guard await pending.next() != nil else { return }
                try Task.checkCancellation()
                let response = try await operation()
                try Task.checkCancellation()
                continuation.yield(response)
                continuation.finish()
            } catch {
                continuation.finish(throwing: error)
            }
        }
        let timer = deadline == .distantFuture ? nil : Task {
            let now = DispatchTime.now().uptimeNanoseconds
            if now < deadline.uptimeNanoseconds {
                do {
                    try await Task.sleep(nanoseconds: deadline.uptimeNanoseconds - now)
                } catch {
                    return
                }
            }
            continuation.finish()
        }
        defer {
            waiter.cancel()
            timer?.cancel()
            permit.finish()
        }
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            permit.yield()
            var iterator = results.makeAsyncIterator()
            return try await iterator.next()
        } onCancel: {
            // The worker is unstructured. Cancel it synchronously, even if
            // this caller has not resumed from the response stream yet.
            waiter.cancel()
            timer?.cancel()
        }
    }
}

extension ToriiClient: NexusToriiSubmitting {
    public func submitNexusTransaction(_ envelope: SignedTransactionEnvelope) async throws -> ToriiSubmitTransactionResponse? {
        try envelope.validateSubmissionHash()
        return try await submitTransaction(data: envelope.norito,
                                            idempotencyKey: envelope.hashHex)
    }

    public func waitForNexusTransactionStatus(hashHex: String,
                                              options: PipelineStatusPollOptions) async throws -> String {
        let status = try await waitForTransactionStatus(hashHex: hashHex, pollOptions: options)
        return status.status.kind
    }
}

public struct SwiftNexusTransactionCodec: NexusTransactionCodec {
    public init() {}

    public func buildTransferPayload(input: NexusTransferInput,
                                     config: NexusAppConfig,
                                     authority: String) throws -> Data {
        try SwiftNexusTransferPayloadEncoder.encode(input: input,
                                                    networkId: config.networkId,
                                                    accountChainDiscriminant: config.accountChainDiscriminant,
                                                    authority: authority)
    }

    public func buildTransferInstructionBox(input: NexusTransferInput,
                                            accountChainDiscriminant: UInt16) throws -> Data {
        let quantity = try KotodamaNumericV1Codec.decodeQuantityJSON(input.quantity).canonicalString
        if let parsed = CanonicalNorito.parsePublicAssetIdLiteral(input.sourceAssetID) {
            try Self.requireCanonicalAccountID(
                parsed.accountId,
                accountChainDiscriminant: accountChainDiscriminant,
                context: "Transfer source asset owner"
            )
            try Self.requireCanonicalAccountID(
                input.destinationAccountID,
                accountChainDiscriminant: accountChainDiscriminant,
                context: "Transfer destination account"
            )
            let nativeAssetDefinitionId: String
            if let dataspaceId = parsed.dataspaceId {
                nativeAssetDefinitionId = "\(parsed.assetDefinitionId)#dataspace:\(dataspaceId)"
            } else {
                nativeAssetDefinitionId = parsed.assetDefinitionId
            }
            if let nativeInstruction = try NoritoNativeBridge.shared.encodeTransferInstructionBox(
                authority: parsed.accountId,
                assetDefinitionId: nativeAssetDefinitionId,
                quantity: quantity,
                destination: input.destinationAccountID
            ) {
                return nativeInstruction
            }
        }
        return try SwiftNexusTransferPayloadEncoder.encodeInstructionBox(
            input: NexusTransferInput(
                sourceAssetID: input.sourceAssetID,
                quantity: quantity,
                destinationAccountID: input.destinationAccountID,
                feePayment: input.feePayment,
                authority: input.authority,
                signingPublicKey: input.signingPublicKey,
                creationTimeMs: input.creationTimeMs,
                ttlMs: input.ttlMs,
                nonce: input.nonce,
                metadata: input.metadata
            ),
            accountChainDiscriminant: accountChainDiscriminant
        )
    }

    private static func requireCanonicalAccountID(
        _ value: String,
        accountChainDiscriminant: UInt16,
        context: String
    ) throws {
        guard value.trimmingCharacters(in: .whitespacesAndNewlines) == value else {
            throw NexusAppError(
                code: "invalid_account_id",
                message: "\(context) must be an exact canonical I105 account for chain discriminant \(accountChainDiscriminant)."
            )
        }
        do {
            let address = try AccountAddress.parseEncoded(
                value,
                expectedPrefix: accountChainDiscriminant
            )
            guard try address.toI105(chainDiscriminant: accountChainDiscriminant) == value else {
                throw NexusAppError(code: "invalid_account_id",
                                    message: "\(context) must use its exact canonical I105 form.")
            }
        } catch let error as NexusAppError {
            throw error
        } catch {
            throw NexusAppError(
                code: "invalid_account_id",
                message: "\(context) must be an exact canonical I105 account for chain discriminant \(accountChainDiscriminant)."
            )
        }
    }

    public func finalizeSignedTransaction(signable: NexusSignableTransaction,
                                          signature: NexusWalletSignature) throws -> SignedTransactionEnvelope {
        guard let algorithm = SigningAlgorithm.allCases.first(where: { $0.wireName == signable.signatureAlgorithm }),
              let envelope = try? SingleInstructionSwiftNoritoEncoder.signedEnvelope(
                  transactionPayload: signable.payloadBytes,
                  signature: signature.signature,
                  authorityWitness: .single(algorithm: algorithm, publicKey: signable.signingPublicKey)
              ),
              NoritoNativeBridge.shared.decodeSignedTransaction(envelope.norito) != nil else {
            throw NexusAppError(code: "invalid_signature", message: "Wallet response cannot form a canonical signed transaction.")
        }
        return SignedTransactionEnvelope(norito: envelope.norito, signedTransaction: envelope.signedTransaction,
                                         payload: signable.payloadBytes, transactionHash: envelope.transactionHash)
    }
}

public final class NexusAppClient {
    private let config: NexusAppConfig
    private let connectTransport: NexusConnectTransport?
    private let transactionCodec: NexusTransactionCodec
    private let toriiSubmitter: NexusToriiSubmitting?

    public init(config: NexusAppConfig,
                connectTransport: NexusConnectTransport? = nil,
                transactionCodec: NexusTransactionCodec = SwiftNexusTransactionCodec(),
                toriiSubmitter: NexusToriiSubmitting? = nil) {
        self.config = config
        self.connectTransport = connectTransport
        self.transactionCodec = transactionCodec
        self.toriiSubmitter = toriiSubmitter
    }

    public func startConnect(options: NexusConnectOptions = NexusConnectOptions()) async throws -> NexusConnectSession {
        guard let connectTransport else {
            throw NexusAppError(code: "connect_transport_unavailable",
                                message: "Connect transport is required to start a Nexus Connect session.")
        }
        return try await connectTransport.startConnect(options: options, config: config)
    }

    public func awaitApproval(session: NexusConnectSession) async throws -> NexusApprovedAccount {
        guard let connectTransport else {
            throw NexusAppError(code: "connect_transport_unavailable",
                                message: "Connect transport is required to await wallet approval.")
        }
        let approved = try await connectTransport.awaitApproval(session: session, config: config)
        guard approved.session == nil else {
            throw NexusAppError(
                code: "approval_session_mismatch",
                message: "Wallet approval must not replace the caller's Connect session."
            )
        }
        guard !approved.accountID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw NexusAppError(code: "approval_missing_account",
                                message: "Wallet approval did not include an account.")
        }
        try requireCanonicalAccountID(approved.accountID,
                                      context: "Wallet approval account")
        for (context, assertedAccount) in [
            ("Configured authority", config.authority),
            ("Connect session approved account", session.approvedAccount),
        ] {
            if let assertedAccount {
                try requireCanonicalAccountID(assertedAccount, context: context)
                guard assertedAccount == approved.accountID else {
                    throw NexusAppError(
                        code: "approval_account_mismatch",
                        message: "\(context) does not match the wallet approval account."
                    )
                }
            }
        }
        let controller = try requireAccountSigningKey(
            approved.accountID,
            context: "Wallet approval account",
            sources: [
                ("Wallet approval signingPublicKey", approved.signingPublicKey),
                ("Connect session signingPublicKey", session.signingPublicKey),
                ("Config signingPublicKey", config.signingPublicKey),
            ]
        )
        let approvedSession = session.withApproval(account: approved.accountID,
                                                   signingPublicKey: controller.publicKey)
        return NexusApprovedAccount(accountID: approved.accountID,
                                    signingPublicKey: controller.publicKey,
                                    session: approvedSession)
    }

    public func buildTransferDraft(input: NexusTransferInput) throws -> NexusTransferDraft {
        if let configuredAuthority = config.authority {
            try requireCanonicalAccountID(configuredAuthority,
                                          context: "Configured authority")
        }
        guard let authority = input.authority ?? config.authority,
              !authority.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw NexusAppError(code: "missing_authority",
                                message: "Transfer authority is required.")
        }
        try requireCanonicalAccountID(authority, context: "Transfer authority")
        try requireCanonicalAccountID(input.destinationAccountID,
                                      context: "Transfer destination account")
        try requireCanonicalAccountID(Self.sourceAssetOwner(input.sourceAssetID),
                                      context: "Transfer source asset owner")
        let controller = try requireAccountSigningKey(
            authority,
            context: "Transfer authority",
            sources: [
                ("Transfer input signingPublicKey", input.signingPublicKey),
                ("Config signingPublicKey", config.signingPublicKey),
            ]
        )
        let quantity = try KotodamaNumericV1Codec
            .decodeQuantityJSON(input.quantity).canonicalString
        let timing = try input.resolvedTiming()
        let normalized = NexusTransferInput(
            sourceAssetID: input.sourceAssetID,
            quantity: quantity,
            destinationAccountID: input.destinationAccountID,
            feePayment: input.feePayment,
            authority: authority,
            signingPublicKey: controller.publicKey,
            creationTimeMs: timing.creationTimeMs,
            ttlMs: timing.ttlMs,
            nonce: timing.nonce,
            metadata: input.metadata
        )
        let payloadBytes = try transactionCodec.buildTransferPayload(input: normalized,
                                                                     config: config,
                                                                     authority: authority)
        let signable = NexusSignableTransaction(payloadBytes: payloadBytes,
                                                payloadHashHex: IrohaHash.hash(payloadBytes).hexLowercase(),
                                                authority: authority,
                                                signingPublicKey: controller.publicKey,
                                                signatureAlgorithm: controller.algorithm.wireName)
        return NexusTransferDraft(input: normalized, signable: signable)
    }

    public func requestSignature(session: NexusConnectSession,
                                 signable: NexusSignableTransaction) async throws -> NexusWalletSignature {
        guard let connectTransport else {
            throw NexusAppError(code: "connect_transport_unavailable",
                                message: "Connect transport is required to request a wallet signature.")
        }
        try requireCanonicalAccountID(signable.authority, context: "Signable authority")
        if let configuredAuthority = config.authority {
            try requireCanonicalAccountID(configuredAuthority,
                                          context: "Configured authority")
        }
        if let approvedAccount = session.approvedAccount {
            try requireCanonicalAccountID(approvedAccount,
                                          context: "Connect session approved account")
        }
        for (context, assertedAccount) in [
            ("Configured authority", config.authority),
            ("Connect session approved account", session.approvedAccount),
        ] {
            if let assertedAccount, assertedAccount != signable.authority {
                throw NexusAppError(
                    code: "approval_account_mismatch",
                    message: "\(context) does not match the signable authority."
                )
            }
        }
        let controller = try requireAccountSigningKey(
            signable.authority,
            context: "Signable authority",
            sources: [
                ("Signable signingPublicKey", signable.signingPublicKey),
                ("Connect session signingPublicKey", session.signingPublicKey),
                ("Config signingPublicKey", config.signingPublicKey),
            ]
        )
        try requireSignableAuthority(signable, controller: controller)
        let signature = try await connectTransport.requestSignature(session: session,
                                                                    signable: signable,
                                                                    config: config)
        try verifyWalletTransactionSignature(signature, controller: controller, payload: signable.payloadBytes)
        return signature
    }

    public func finalizeAndSubmit(signable: NexusSignableTransaction,
                                  signature: NexusWalletSignature,
                                  options: NexusFinalizeOptions = NexusFinalizeOptions()) async throws -> NexusTransferReceipt {
        try options.validateForSubmission()
        let controller = try requireAccountSigningKey(
            signable.authority,
            context: "Signable authority",
            sources: [
                ("Signable signingPublicKey", signable.signingPublicKey),
                ("Config signingPublicKey", config.signingPublicKey),
            ]
        )
        try requireSignableAuthority(signable, controller: controller)
        try verifyWalletTransactionSignature(signature, controller: controller, payload: signable.payloadBytes)
        let envelope = try transactionCodec.finalizeSignedTransaction(signable: signable,
                                                                      signature: signature)
        guard let toriiSubmitter else {
            throw NexusAppError(code: "torii_client_unavailable",
                                message: "Torii submitter is required to submit a signed Nexus transfer.")
        }
        try Task.checkCancellation()
        let hash = envelope.hashHex
        let submission: ToriiSubmitTransactionResponse?
        do {
            // A nil receipt is a valid acknowledgement. A stream that ended
            // without yielding even that acknowledgement means cancellation.
            guard let acknowledgement = try await toriiSubmitter.waitForResponse(operation: {
                try await toriiSubmitter.submitNexusTransaction(envelope)
            }) else { throw CancellationError() }
            submission = acknowledgement
        } catch {
            throw NexusAppError(code: "submit_failed",
                                message: "Torii submission outcome is unknown: \(error.localizedDescription)",
                                submissionState: .unknown(transactionHashHex: hash))
        }
        if let submission, submission.hash != hash || submission.payload.signedTransactionHash != hash {
            throw NexusAppError(code: "transaction_hash_mismatch",
                                message: "Torii receipt hashes must both match the submitted transaction \(hash).",
                                submissionState: .unknown(transactionHashHex: hash))
        }
        let status: String?
        if options.waitForFinalStatus {
            let submitted = NexusAppError.SubmissionState.submitted(transactionHashHex: hash)
            let cancelled = NexusAppError(code: "status_wait_aborted",
                                          message: "Status wait cancelled after submitting transaction \(hash).",
                                          submissionState: submitted)
            if Task.isCancelled { throw cancelled }
            // A custom submitter can return a status even after cancellation or timeout.
            let timeout = options.pipelineStatusPollOptions.timeout
            let deadline = timeout > 0 ? DispatchTime.now() + timeout : .distantFuture
            let observedStatus: String?
            do {
                observedStatus = try await toriiSubmitter.waitForResponse(deadline: deadline) {
                    try await toriiSubmitter.waitForNexusTransactionStatus(
                        hashHex: hash, options: options.pipelineStatusPollOptions
                    )
                }
            } catch {
                if Task.isCancelled || error is CancellationError { throw cancelled }
                throw NexusAppError(code: "status_wait_failed",
                                    message: "Failed while waiting for Torii pipeline status: \(error.localizedDescription)",
                                    submissionState: submitted)
            }
            if Task.isCancelled { throw cancelled }
            guard let observedStatus, DispatchTime.now() < deadline else {
                throw NexusAppError(code: "status_wait_failed",
                                    message: "Timed out waiting for Torii pipeline status for transaction \(hash).",
                                    submissionState: submitted)
            }
            guard observedStatus == PipelineTransactionState.applied.kind else {
                throw NexusAppError(
                    code: "status_wait_non_applied",
                    message: "Torii status waiter returned \(observedStatus). Canonical Applied status is required.",
                    submissionState: submitted
                )
            }
            status = observedStatus
        } else {
            status = nil
        }
        return NexusTransferReceipt(transactionHashHex: hash,
                                    signedTransaction: envelope,
                                    submission: submission,
                                    finalStatus: status)
    }

    public func transferWithWallet(session: NexusConnectSession,
                                   input: NexusTransferInput,
                                   options: NexusFinalizeOptions = NexusFinalizeOptions()) async throws -> NexusTransferReceipt {
        try options.validateForSubmission()
        for (context, account) in [
            ("Connect session approved account", session.approvedAccount),
            ("Transfer authority", input.authority),
            ("Configured authority", config.authority),
        ] {
            if let account {
                try requireCanonicalAccountID(account, context: context)
            }
        }
        guard let authority = input.authority ?? session.approvedAccount ?? config.authority else {
            throw NexusAppError(code: "missing_authority",
                                message: "Transfer authority is required.")
        }
        if let approvedAccount = session.approvedAccount,
           let requestedAuthority = input.authority,
           approvedAccount != requestedAuthority {
            throw NexusAppError(code: "approval_account_mismatch",
                                message: "Transfer authority does not match the approved wallet account.")
        }
        let controller = try requireAccountSigningKey(
            authority,
            context: "Transfer authority",
            sources: [
                ("Transfer input signingPublicKey", input.signingPublicKey),
                ("Connect session signingPublicKey", session.signingPublicKey),
                ("Config signingPublicKey", config.signingPublicKey),
            ]
        )
        let draft = try buildTransferDraft(input: input.with(authority: authority,
                                                            signingPublicKey: controller.publicKey))
        try Task.checkCancellation()
        let walletSignature = try await requestSignature(session: session, signable: draft.signable)
        return try await finalizeAndSubmit(signable: draft.signable,
                                           signature: walletSignature,
                                           options: options)
    }

    private func requireCanonicalAccountID(_ value: String,
                                           context: String) throws {
        guard value.trimmingCharacters(in: .whitespacesAndNewlines) == value else {
            throw NexusAppError(
                code: "invalid_account_id",
                message: "\(context) must be an exact canonical I105 account for chain discriminant \(config.accountChainDiscriminant)."
            )
        }
        do {
            let address = try AccountAddress.parseEncoded(
                value,
                expectedPrefix: config.accountChainDiscriminant
            )
            guard try address.toI105(chainDiscriminant: config.accountChainDiscriminant) == value else {
                throw NexusAppError(code: "invalid_account_id",
                                    message: "\(context) must use its exact canonical I105 form.")
            }
        } catch let error as NexusAppError {
            throw error
        } catch {
            throw NexusAppError(
                code: "invalid_account_id",
                message: "\(context) must be an exact canonical I105 account for chain discriminant \(config.accountChainDiscriminant)."
            )
        }
    }

    private func requireAccountSigningKey(
        _ accountID: String,
        context: String,
        sources: [(String, Data?)]
    ) throws -> NexusAccountSigningKey {
        try requireCanonicalAccountID(accountID, context: context)
        let address: AccountAddress
        do {
            address = try AccountAddress.parseEncoded(
                accountID,
                expectedPrefix: config.accountChainDiscriminant
            )
        } catch {
            throw NexusAppError(
                code: "missing_signing_public_key",
                message: "\(context) must be a single-key account."
            )
        }
        // The id names the algorithm only; each supplied key must commit to the account.
        guard let algorithm = address.singleKeyAlgorithm else {
            throw NexusAppError(
                code: "missing_signing_public_key",
                message: "\(context) must be a single-key account."
            )
        }
        var signingKey: NexusAccountSigningKey?
        for (field, value) in sources {
            guard let value else { continue }
            do {
                try AccountAddress.admitPublicKey(value, algorithm: algorithm.wireName)
            } catch {
                throw NexusAppError(code: "invalid_signing_public_key",
                                    message: "\(field) is not a valid \(algorithm.wireName) public key.")
            }
            guard AccountIdCodec.binds(.single(algorithm: algorithm, publicKey: value), account: address) else {
                throw NexusAppError(
                    code: "approval_account_mismatch",
                    message: "\(field) does not control \(context)."
                )
            }
            signingKey = NexusAccountSigningKey(algorithm: algorithm, publicKey: value)
        }
        guard let signingKey else {
            throw NexusAppError(
                code: "missing_signing_public_key",
                message: "\(context) did not provide a signing public key."
            )
        }
        return signingKey
    }

    private func requireSignableAuthority(_ signable: NexusSignableTransaction,
                                          controller: NexusAccountSigningKey) throws {
        try requireSignatureAlgorithm(signable.signatureAlgorithm, controller.algorithm)
        guard config.authority == nil || config.authority == signable.authority else {
            throw NexusAppError(code: "approval_account_mismatch", message: "Signable authority differs from the configured authority.")
        }
        guard signable.payloadHashHex == IrohaHash.hash(signable.payloadBytes).hexLowercase() else {
            throw NexusAppError(code: "invalid_signature", message: "Transaction payload hash does not match its bytes.")
        }
        try SwiftNexusTransferPayloadEncoder.requireIdentity(in: signable.payloadBytes,
                                                            authority: signable.authority,
                                                            config: config)
    }

    private static func sourceAssetOwner(_ sourceAssetID: String) throws -> String {
        let parts = sourceAssetID.split(separator: "#", omittingEmptySubsequences: false)
        guard (2...3).contains(parts.count), !parts[1].isEmpty else {
            throw NexusAppError(code: "invalid_account_id",
                                message: "Transfer source asset must contain one canonical owner account.")
        }
        if parts.count == 3 {
            let scope = String(parts[2])
            let prefix = "dataspace:"
            let digits = scope.hasPrefix(prefix) ? String(scope.dropFirst(prefix.count)) : ""
            guard !digits.isEmpty,
                  digits.utf8.allSatisfy({ $0 >= 0x30 && $0 <= 0x39 }),
                  digits == "0" || digits.utf8.first != 0x30,
                  UInt64(digits) != nil else {
                throw NexusAppError(
                    code: "invalid_account_id",
                    message: "Transfer source asset scope must be a canonical dataspace:<u64> suffix."
                )
            }
        }
        return String(parts[1])
    }
}

private enum SwiftNexusTransferPayloadEncoder {
    private static let instructionWireName = "iroha.transfer"
    private static let transferBoxTypeName = "iroha_data_model::isi::transfer::TransferBox"
    private static let transferBoxAssetDiscriminant: UInt32 = 2

    private struct TransferInstructionInput {
        let sourceAssetID: String
        let quantity: String
        let destinationAccountID: String
    }

    static func encode(input: NexusTransferInput,
                       networkId: NetworkId,
                       accountChainDiscriminant: UInt16,
                       authority: String) throws -> Data {
        let quantity = try KotodamaNumericV1Codec.decodeQuantityJSON(input.quantity).canonicalString
        let timing = try input.resolvedTiming()
        let instruction = TransferInstructionInput(
            sourceAssetID: input.sourceAssetID,
            quantity: quantity,
            destinationAccountID: input.destinationAccountID
        )
        return try encodePayload(
            instructions: [instruction],
            networkId: networkId,
            accountChainDiscriminant: accountChainDiscriminant,
            authority: authority,
            creationTimeMs: timing.creationTimeMs,
            ttlMs: timing.ttlMs,
            nonce: timing.nonce,
            feePayment: input.feePayment,
            metadata: input.metadata.mapValues { .string($0) }
        )
    }

    private static func encodePayload(instructions instructionInputs: [TransferInstructionInput],
                                      networkId: NetworkId,
                                      accountChainDiscriminant: UInt16,
                                      authority: String,
                                      creationTimeMs: UInt64,
                                      ttlMs: UInt64,
                                      nonce: UInt32?,
                                      feePayment: FeePaymentIntent,
                                      metadata: [String: ToriiJSONValue]) throws -> Data {
        guard !instructionInputs.isEmpty else {
            throw NexusAppError(code: "empty_transfer_instructions",
                                message: "At least one transfer instruction is required.")
        }
        var instructions = CompactNoritoWriter()
        instructions.writeUInt64LE(UInt64(instructionInputs.count))
        for input in instructionInputs {
            instructions.writeField(
                try encodeTransferInstruction(
                    input: input,
                    accountChainDiscriminant: accountChainDiscriminant
                )
            )
        }

        var executable = CompactNoritoWriter()
        executable.writeUInt32LE(0)
        executable.writeField(instructions.data)

        var payload = CompactNoritoWriter()
        payload.writeField(encodeNetworkId(networkId))
        payload.writeField(
            try encodeAccountId(authority,
                                accountChainDiscriminant: accountChainDiscriminant)
        )
        payload.writeField(CompactNorito.encodeUInt64(creationTimeMs))
        payload.writeField(executable.data)
        payload.writeField(try CompactNorito.encodeOption(ttlMs, encode: CompactNorito.encodeUInt64))
        payload.writeField(try CompactNorito.encodeOption(nonce, encode: CompactNorito.encodeUInt32))
        payload.writeField(try feePayment.compactNorito())

        payload.writeField(try encodeMetadata(metadata))
        payload.writeField(Data([0]))
        return payload.data
    }

    static func encodeInstructionBox(input: NexusTransferInput,
                                     accountChainDiscriminant: UInt16) throws -> Data {
        try encodeTransferInstruction(
            input: TransferInstructionInput(
                sourceAssetID: input.sourceAssetID,
                quantity: input.quantity,
                destinationAccountID: input.destinationAccountID
            ),
            accountChainDiscriminant: accountChainDiscriminant
        )
    }

    private static func encodeTransferInstruction(input: TransferInstructionInput,
                                                  accountChainDiscriminant: UInt16) throws -> Data {
        var transfer = CompactNoritoWriter()
        transfer.writeField(
            try encodeAssetId(input.sourceAssetID,
                              accountChainDiscriminant: accountChainDiscriminant)
        )
        transfer.writeField(try encodeNumeric(input.quantity))
        transfer.writeField(
            try encodeAccountId(input.destinationAccountID,
                                accountChainDiscriminant: accountChainDiscriminant)
        )

        var transferBox = CompactNoritoWriter()
        transferBox.writeUInt32LE(transferBoxAssetDiscriminant)
        transferBox.writeField(transfer.data)
        let framedTransfer = noritoEncode(typeName: transferBoxTypeName,
                                          payload: transferBox.data,
                                          flags: NoritoHeader.compactLen)

        var instruction = CompactNoritoWriter()
        instruction.writeField(CompactNorito.encodeString(instructionWireName))
        instruction.writeField(CanonicalNorito.encodeBytesVec(framedTransfer))
        return instruction.data
    }

    static func requireIdentity(in payload: Data, authority: String, config: NexusAppConfig) throws {
        var reader = CanonicalNoritoReader(data: payload)
        guard try reader.readCompactField() == encodeNetworkId(config.networkId),
              try reader.readCompactField() == encodeAccountId(authority, accountChainDiscriminant: config.accountChainDiscriminant) else {
            throw NexusAppError(code: "approval_account_mismatch",
                                message: "Transaction payload does not match the authorized account and network.")
        }
    }

    private static func encodeNetworkId(_ value: NetworkId) -> Data {
        var writer = CompactNoritoWriter()
        writer.writeUInt32LE(0)
        writer.writeLength(UInt64(NetworkId.byteCount))
        writer.writeBytes(value.bytes)
        return writer.data
    }

    private static func encodeAccountId(_ value: String,
                                        accountChainDiscriminant: UInt16) throws -> Data {
        do {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.utf8.elementsEqual(value.utf8) else {
                throw CanonicalNoritoError.invalidAccountId(value)
            }
            let address = try AccountAddress.fromI105(
                trimmed,
                expectedPrefix: accountChainDiscriminant
            )
            guard try address.toI105(networkPrefix: accountChainDiscriminant).utf8
                .elementsEqual(trimmed.utf8) else {
                throw CanonicalNoritoError.invalidAccountId(value)
            }
            return AccountIdCodec.encode(address)
        } catch {
            throw CanonicalNoritoError.invalidAccountId(value)
        }
    }

    private static func encodeAssetId(_ assetId: String,
                                      accountChainDiscriminant: UInt16) throws -> Data {
        guard let parsed = CanonicalNorito.parsePublicAssetIdLiteral(assetId),
              let definitionBytes = AssetDefinitionAddress.decode(parsed.assetDefinitionId) else {
            throw CanonicalNoritoError.invalidAssetId(assetId)
        }
        var writer = CompactNoritoWriter()
        writer.writeField(
            try encodeAccountId(parsed.accountId,
                                accountChainDiscriminant: accountChainDiscriminant)
        )
        writer.writeField(encodeAssetDefinitionAddress(definitionBytes))
        writer.writeField(CompactNorito.encodeAssetBalanceScope(parsed.dataspaceId))
        return writer.data
    }

    private static func encodeAssetDefinitionAddress(_ bytes: Data) -> Data {
        var writer = CompactNoritoWriter()
        writer.writeByteFields(bytes)
        return writer.data
    }

    private static func encodeNumeric(_ value: String) throws -> Data {
        let canonical = try KotodamaNumericV1Codec.decodeQuantityJSON(value).canonicalString
        let numeric = try CanonicalNorito.parseNumeric(canonical)
        let mantissaBytes = try numeric.mantissaBytes(maxBytes: CanonicalNorito.maxBigIntBytes)
        var bigintWriter = CompactNoritoWriter()
        bigintWriter.writeUInt32LE(UInt32(mantissaBytes.count))
        bigintWriter.writeBytes(mantissaBytes)

        var writer = CompactNoritoWriter()
        writer.writeField(bigintWriter.data)
        writer.writeField(CompactNorito.encodeUInt32(numeric.scale))
        return writer.data
    }

    private static func encodeMetadata(_ metadata: [String: ToriiJSONValue]) throws -> Data {
        var writer = CompactNoritoWriter()
        let keys = metadata.keys.sorted()
        writer.writeUInt64LE(UInt64(keys.count))
        for key in keys {
            guard let value = metadata[key] else { continue }
            writer.writeField(try encodeMetadataEntry(key: key, value: value))
        }
        return writer.data
    }

    private static func encodeMetadataEntry(key: String, value: ToriiJSONValue) throws -> Data {
        var entry = CompactNoritoWriter()
        entry.writeField(CompactNorito.encodeString(key))
        let jsonString = try CanonicalNorito.jsonString(from: value)
        var jsonField = CompactNoritoWriter()
        jsonField.writeField(CompactNorito.encodeString(jsonString))
        entry.writeField(jsonField.data)
        return entry.data
    }
}

/// A signing key supplied for a single-key account and bound to it by its commitment.
private struct NexusAccountSigningKey {
    let algorithm: SigningAlgorithm
    let publicKey: Data
}

private func requireSignatureAlgorithm(_ label: String, _ expected: SigningAlgorithm) throws {
    guard label == expected.wireName else {
        throw NexusAppError(code: "unsupported_signature_algorithm",
                            message: "Signature algorithm must match the authority's registered algorithm.")
    }
}

private func verifyWalletTransactionSignature(_ signature: NexusWalletSignature,
                                              controller: NexusAccountSigningKey,
                                              payload: Data) throws {
    try requireSignatureAlgorithm(signature.algorithm, controller.algorithm)
    guard NoritoNativeBridge.shared.verifyDetached(algorithm: controller.algorithm,
                                                  publicKey: controller.publicKey,
                                                  message: IrohaHash.hash(payload),
                                                  signature: signature.signature) == true else {
        throw NexusAppError(code: "invalid_signature",
                            message: "Wallet signature does not verify for this authority and transaction payload.")
    }
}

private extension Data {
    func hexLowercase() -> String {
        map { String(format: "%02x", $0) }.joined()
    }
}
