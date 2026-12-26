import Foundation

/// Local bridge failures. Payment failures remain owned by `NativePaymentOutcome`.
public enum NativePaymentBridgeError: Error, Equatable, Sendable {
    case bridgeUnavailable
    case closed
    case invalidInput
    case invalidNativeOutput
    case differentBinding
    case native(code: Int32)
}

/// Strict local resource and software-signing configuration for the native SDK.
/// Keys and bearer tokens are supplied separately, never encoded in this object.
/// The allocation budget covers native bridge input snapshots and retained
/// output bytes. The SDK owns its storage separately.
public struct NativePaymentSessionConfiguration: Encodable, Sendable {
    public let networkId: NetworkId
    public let chainId: String
    public let authority: String
    public let accountChainDiscriminant: UInt16
    public let toriiURL: String
    public let signingAlgorithm: String
    public let journals: String
    public let finalityCheckpoints: String
    public let allocationBudgetBytes: UInt32
    public let retainedDecisions: UInt32
    public let maxAcceptedCalls: UInt16
    public let maxBlockingWorkers: UInt16

    public init(networkId: NetworkId, chainId: String, authority: String,
                accountChainDiscriminant: UInt16, toriiURL: String, signingAlgorithm: String,
                journals: String, finalityCheckpoints: String,
                allocationBudgetBytes: UInt32 = 134_217_728, retainedDecisions: UInt32 = 64,
                maxAcceptedCalls: UInt16 = 4, maxBlockingWorkers: UInt16 = 2) throws {
        guard !chainId.isEmpty, chainId.utf8.count <= 1024,
              !authority.isEmpty, authority.utf8.count <= 16_384,
              !toriiURL.isEmpty, toriiURL.utf8.count <= 8192,
              !signingAlgorithm.isEmpty, signingAlgorithm.utf8.count <= 64,
              !journals.isEmpty, journals.utf8.count <= 4096,
              !finalityCheckpoints.isEmpty, finalityCheckpoints.utf8.count <= 4096,
              accountChainDiscriminant > 0,
              allocationBudgetBytes > 0, retainedDecisions >= 3,
              (1...64).contains(maxAcceptedCalls), (1...8).contains(maxBlockingWorkers) else {
            throw NativePaymentBridgeError.invalidInput
        }
        self.networkId = networkId; self.chainId = chainId; self.authority = authority
        self.accountChainDiscriminant = accountChainDiscriminant; self.toriiURL = toriiURL
        self.signingAlgorithm = signingAlgorithm; self.journals = journals
        self.finalityCheckpoints = finalityCheckpoints; self.allocationBudgetBytes = allocationBudgetBytes
        self.retainedDecisions = retainedDecisions; self.maxAcceptedCalls = maxAcceptedCalls
        self.maxBlockingWorkers = maxBlockingWorkers
    }
    enum CodingKeys: String, CodingKey {
        case networkId = "network_id", chainId = "chain_id", authority
        case accountChainDiscriminant = "account_chain_discriminant", toriiURL = "torii_url"
        case signingAlgorithm = "signing_algorithm", journals, finalityCheckpoints = "finality_checkpoints"
        case allocationBudgetBytes = "allocation_budget_bytes", retainedDecisions = "retained_decisions"
        case maxAcceptedCalls = "max_accepted_calls", maxBlockingWorkers = "max_blocking_workers"
    }
}

/// One bounded observation. Only `submit` may explicitly authorize a replacement attempt.
public struct NativePaymentRunOptions: Encodable, Sendable {
    public let observationTimeoutMilliseconds: UInt32
    public let pollIntervalMilliseconds: UInt32
    public let maxFinalityProofReads: UInt16
    public let retransmitIdenticalBytes: Bool
    public let retryRejectedStep: Bool
    public init(observationTimeoutMilliseconds: UInt32 = 30_000, pollIntervalMilliseconds: UInt32 = 500,
                maxFinalityProofReads: UInt16 = 64, retransmitIdenticalBytes: Bool = false,
                retryRejectedStep: Bool = false) throws {
        guard observationTimeoutMilliseconds > 0, pollIntervalMilliseconds > 0, maxFinalityProofReads > 0 else {
            throw NativePaymentBridgeError.invalidInput
        }
        self.observationTimeoutMilliseconds = observationTimeoutMilliseconds
        self.pollIntervalMilliseconds = pollIntervalMilliseconds; self.maxFinalityProofReads = maxFinalityProofReads
        self.retransmitIdenticalBytes = retransmitIdenticalBytes; self.retryRejectedStep = retryRejectedStep
    }
    enum CodingKeys: String, CodingKey {
        case observationTimeoutMilliseconds = "observation_timeout_ms", pollIntervalMilliseconds = "poll_interval_ms"
        case maxFinalityProofReads = "max_finality_proof_reads", retransmitIdenticalBytes = "retransmit_identical_bytes"
        case retryRejectedStep = "retry_rejected_step"
    }
}

/// Typed bridge owners are internal; public callers cannot construct receipt handles.
enum NativePaymentOwnerKind: String, CaseIterable { case session, operation, call, outcome, receipt, inbox, receiver, bytes; case linkedReturn = "linked_return" }
enum NativePaymentAction: String { case submit, resume, recover }
protocol NativePaymentDriver: AnyObject, Sendable {
    func session(config: Data, genesis: Data, pins: Data, key: Data, token: Data, finalityKey: Data) throws -> UInt64
    func payment(_ session: UInt64, intent: Data, fees: Data) throws -> UInt64
    func fullReturn(_ session: UInt64, original: UInt64, expiry: Data, fees: Data) throws -> UInt64
    func returnTerms(_ operation: UInt64) throws -> Data?
    func linkedReturn(_ outcome: UInt64) throws -> UInt64
    func linkedReceipt(_ linked: UInt64, original: Bool) throws -> UInt64
    func returnLink(_ linked: UInt64) throws -> Data
    func verifyReturn(original: UInt64, reverse: UInt64, expiry: Data, fees: Data) throws -> UInt64
    func operationId(_ operation: UInt64) throws -> Data
    func start(_ operation: UInt64, action: NativePaymentAction, options: Data) throws -> UInt64
    func wait(_ call: UInt64) throws -> UInt64
    func cancel(_ call: UInt64) throws
    func info(_ outcome: UInt64) throws -> Data
    func receipt(_ outcome: UInt64) throws -> UInt64
    func projection(_ receipt: UInt64, kind: UInt8) throws -> Data
    func receiver(options: Data, genesis: Data, pins: Data, intent: Data) throws -> UInt64
    func verify(_ receiver: UInt64, bytes: Data, execution: Bool) throws -> UInt64
    func inbox(options: Data) throws -> UInt64
    func credit(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> UInt8
    func notification(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> Data?
    func acknowledge(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws
    func close(_ handle: UInt64, kind: NativePaymentOwnerKind) throws
}

/// Locks cover short ownership operations, never the blocking payment wait.
final class NativePaymentOwner: @unchecked Sendable {
    let driver: NativePaymentDriver
    private let kind: NativePaymentOwnerKind
    private let lock = NSLock()
    private var handle: UInt64
    init(_ handle: UInt64, kind: NativePaymentOwnerKind, driver: NativePaymentDriver) throws {
        guard handle > 0 else { throw NativePaymentBridgeError.invalidNativeOutput }
        self.handle = handle; self.kind = kind; self.driver = driver
    }
    deinit { try? close() }
    func withHandle<T>(_ body: (UInt64) throws -> T) throws -> T {
        lock.lock(); defer { lock.unlock() }
        guard handle != 0 else { throw NativePaymentBridgeError.closed }
        return try body(handle)
    }
    private static let pairLock = NSLock()
    static func withHandles<T>(_ first: NativePaymentOwner, _ second: NativePaymentOwner,
                               _ body: (UInt64, UInt64) throws -> T) throws -> T {
        if first === second { return try first.withHandle { try body($0, $0) } }
        // Pair calls acquire the same short admission lock before either owner,
        // including callers verifying the same two receipts in reverse order.
        pairLock.lock(); defer { pairLock.unlock() }
        return try first.withHandle { a in try second.withHandle { b in try body(a, b) } }
    }
    func close() throws {
        lock.lock(); let original = handle; handle = 0; lock.unlock()
        if original != 0 { try driver.close(original, kind: kind) }
    }
    func cancel() { try? withHandle { try driver.cancel($0) } }
    func wait() throws -> UInt64 {
        // Only the queue closure owns closing this internal call. Cancellation may
        // concurrently signal it; its handle stays published until wait returns.
        let original = try withHandle { $0 }
        defer { try? close() }
        return try driver.wait(original)
    }
}

func nativePaymentBound(_ bytes: Data, maximum: Int, allowEmpty: Bool = false) throws -> Data {
    guard bytes.count <= maximum, allowEmpty || !bytes.isEmpty else { throw NativePaymentBridgeError.invalidInput }
    return bytes
}
func nativePaymentDriver() throws -> NativePaymentDriver {
    #if canImport(Darwin)
    return try NativePaymentNativeDriver.loaded()
    #else
    throw NativePaymentBridgeError.bridgeUnavailable
    #endif
}

/// Pending-payment journal and authenticated checkpoint session owned by Rust.
/// Use a caller-selected work queue for waits. Swift-managed key/token copies have
/// no memory-erasure guarantee. Retain the same independent 32-byte finality
/// key across restarts to open the authenticated per-payment checkpoints.
public final class NativePaymentSession: @unchecked Sendable {
    private let owner: NativePaymentOwner
    private let queue: DispatchQueue
    public convenience init(configuration: NativePaymentSessionConfiguration, signedGenesis: Data,
                            pins: NoritoJSON, softwareKey: Data, bearerToken: Data = Data(), finalityKey: Data,
                            workQueue: DispatchQueue) throws {
        try self.init(configuration: configuration, signedGenesis: signedGenesis, pins: pins,
                      softwareKey: softwareKey, bearerToken: bearerToken, finalityKey: finalityKey, workQueue: workQueue,
                      driver: nativePaymentDriver())
    }
    init(configuration: NativePaymentSessionConfiguration, signedGenesis: Data, pins: NoritoJSON,
         softwareKey: Data, bearerToken: Data, finalityKey: Data,
         workQueue: DispatchQueue, driver: NativePaymentDriver) throws {
        guard finalityKey.count == 32, finalityKey.contains(where: { $0 != 0 }) else {
            throw NativePaymentBridgeError.invalidInput
        }
        let genesis = try nativePaymentBound(signedGenesis, maximum: 8 * 1024 * 1024)
        let trust = try nativePaymentBound(pins.data, maximum: 1024 * 1024)
        let key = try nativePaymentBound(softwareKey, maximum: 16_384)
        let token = try nativePaymentBound(bearerToken, maximum: 65_536, allowEmpty: true)
        owner = try NativePaymentOwner(driver.session(config: NoritoJSON(configuration).data,
                                                      genesis: genesis, pins: trust, key: key, token: token, finalityKey: finalityKey),
                                       kind: .session, driver: driver)
        queue = workQueue
    }
    /// Bind complete canonical SettleAtomic intent and fee JSON; no paid call starts here.
    public func payment(intent: NoritoJSON, fees: NoritoJSON) throws -> NativePaymentOperation {
        let intent = try nativePaymentBound(intent.data, maximum: 1024 * 1024)
        let fees = try nativePaymentBound(fees.data, maximum: 1024 * 1024)
        let operation = try owner.withHandle { try owner.driver.payment($0, intent: intent, fees: fees) }
        return try NativePaymentOperation(operation, driver: owner.driver, queue: queue)
    }
    /// Construct a linked reverse payment from an opaque original success receipt.
    /// The positive unsigned expiry is canonical decimal text; Rust validates its
    /// exact value and constructs all return terms. No paid call starts here.
    public func fullReturn(original: NativePaymentVerifiedReceipt, expiryHeight: String,
                           fees: NoritoJSON) throws -> NativePaymentOperation {
        guard owner.driver === original.owner.driver else { throw NativePaymentBridgeError.differentBinding }
        guard !expiryHeight.isEmpty, expiryHeight.utf8.count <= 20 else { throw NativePaymentBridgeError.invalidInput }
        let expiry = Data(expiryHeight.utf8)
        let fees = try nativePaymentBound(fees.data, maximum: 1024 * 1024)
        let handle = try NativePaymentOwner.withHandles(owner, original.owner) {
            try owner.driver.fullReturn($0, original: $1, expiry: expiry, fees: fees)
        }
        return try NativePaymentOperation(handle, driver: owner.driver, queue: queue)
    }
    /// Stop accepting operations. Already accepted calls retain native custody.
    public func close() throws { try owner.close() }
}

/// One exact payment identity. Rust alone owns signing, retries, observation and restart recovery.
public final class NativePaymentOperation: @unchecked Sendable {
    private let owner: NativePaymentOwner
    private let queue: DispatchQueue
    init(_ handle: UInt64, driver: NativePaymentDriver, queue: DispatchQueue) throws {
        owner = try NativePaymentOwner(handle, kind: .operation, driver: driver); self.queue = queue
    }
    public func id() throws -> String {
        let bytes = try owner.withHandle { try owner.driver.operationId($0) }
        guard bytes.count == 64, bytes.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              let id = String(data: bytes, encoding: .utf8) else { throw NativePaymentBridgeError.invalidNativeOutput }
        return id
    }
    /// Informational native terms for a full return; absent for an ordinary payment.
    public func returnTerms() throws -> NoritoJSON? {
        guard let bytes = try owner.withHandle({ try owner.driver.returnTerms($0) }) else { return nil }
        return try NoritoJSON(data: bytes)
    }
    public func submit(options: NativePaymentRunOptions) async throws -> NativePaymentOutcome { try await run(.submit, options) }
    public func resume(options: NativePaymentRunOptions) async throws -> NativePaymentOutcome { try await run(.resume, options) }
    /// Read-only recovery of this pending payment and its authenticated receipt.
    public func recover(options: NativePaymentRunOptions) async throws -> NativePaymentOutcome { try await run(.recover, options) }
    public func close() throws { try owner.close() }
    private func run(_ action: NativePaymentAction, _ options: NativePaymentRunOptions) async throws -> NativePaymentOutcome {
        try Task.checkCancellation()
        guard action == .submit || !options.retryRejectedStep,
              action != .recover || !options.retransmitIdenticalBytes else { throw NativePaymentBridgeError.invalidInput }
        let bytes = try NoritoJSON(options).data
        let handle = try owner.withHandle { operation in
            // Another caller may have held the operation lock through cancellation.
            // Check again before reserving one of the session's native calls.
            try Task.checkCancellation()
            return try owner.driver.start(operation, action: action, options: bytes)
        }
        let call = try NativePaymentOwner(handle, kind: .call, driver: owner.driver)
        // The closure retains the accepted call through actual native teardown.
        // Cancellation signals only; it cannot promise prompt completion.
        return try await withTaskCancellationHandler(operation: {
            let outcome: NativePaymentOutcome = try await withCheckedThrowingContinuation { continuation in
                queue.async {
                    do { continuation.resume(returning: try NativePaymentOutcome(call.wait(), driver: call.driver)) }
                    catch { continuation.resume(throwing: error) }
                }
            }
            if Task.isCancelled { try? outcome.close(); throw CancellationError() }
            return outcome
        }, onCancel: { call.cancel() })
    }
}

/// Owns the original native result, including its typed error, until closed.
/// Status JSON is informational. Only `receipt()` yields verified settlement authority.
public final class NativePaymentOutcome: @unchecked Sendable {
    private let owner: NativePaymentOwner
    init(_ handle: UInt64, driver: NativePaymentDriver) throws {
        owner = try NativePaymentOwner(handle, kind: .outcome, driver: driver)
    }
    public func info() throws -> NoritoJSON {
        try NoritoJSON(data: owner.withHandle { try owner.driver.info($0) })
    }
    public func receipt() throws -> NativePaymentVerifiedReceipt? {
        let handle = try owner.withHandle { try owner.driver.receipt($0) }
        return handle == 0 ? nil : try NativePaymentVerifiedReceipt(handle, driver: owner.driver)
    }
    /// Obtain an authenticated link only from its native success owner.
    public func linkedReturn() throws -> NativePaymentVerifiedReturn? {
        let handle = try owner.withHandle { try owner.driver.linkedReturn($0) }
        return handle == 0 ? nil : try NativePaymentVerifiedReturn(handle, driver: owner.driver)
    }
    public func close() throws { try owner.close() }
}

/// A native-verified link between an unchanged original success and its reverse payment.
/// JSON projections never recreate this capability or change the original settlement.
public final class NativePaymentVerifiedReturn: @unchecked Sendable {
    private let owner: NativePaymentOwner
    fileprivate init(_ handle: UInt64, driver: NativePaymentDriver) throws {
        owner = try NativePaymentOwner(handle, kind: .linkedReturn, driver: driver)
    }
    public static func verify(original: NativePaymentVerifiedReceipt, reverse: NativePaymentVerifiedReceipt,
                              expiryHeight: String, fees: NoritoJSON) throws -> NativePaymentVerifiedReturn {
        let driver = original.owner.driver
        guard driver === reverse.owner.driver else { throw NativePaymentBridgeError.differentBinding }
        guard !expiryHeight.isEmpty, expiryHeight.utf8.count <= 20 else { throw NativePaymentBridgeError.invalidInput }
        let expiry = Data(expiryHeight.utf8)
        let fees = try nativePaymentBound(fees.data, maximum: 1024 * 1024)
        let handle = try NativePaymentOwner.withHandles(original.owner, reverse.owner) {
            try driver.verifyReturn(original: $0, reverse: $1, expiry: expiry, fees: fees)
        }
        return try NativePaymentVerifiedReturn(handle, driver: driver)
    }
    public func original() throws -> NativePaymentVerifiedReceipt {
        try NativePaymentVerifiedReceipt(owner.withHandle { try owner.driver.linkedReceipt($0, original: true) }, driver: owner.driver)
    }
    public func reverse() throws -> NativePaymentVerifiedReceipt {
        try NativePaymentVerifiedReceipt(owner.withHandle { try owner.driver.linkedReceipt($0, original: false) }, driver: owner.driver)
    }
    /// Informational exact native link fields; no managed comparison or authority reconstruction.
    public func link() throws -> NoritoJSON { try NoritoJSON(data: owner.withHandle { try owner.driver.returnLink($0) }) }
    public func close() throws { try owner.close() }
}

/// Opaque successful-execution capability. Serialized projections cannot recreate it.
public final class NativePaymentVerifiedReceipt: @unchecked Sendable {
    fileprivate let owner: NativePaymentOwner
    init(_ handle: UInt64, driver: NativePaymentDriver) throws {
        owner = try NativePaymentOwner(handle, kind: .receipt, driver: driver)
    }
    public func transactionHash() throws -> String {
        let bytes = try owner.withHandle { try owner.driver.projection($0, kind: 0) }
        guard let text = String(data: bytes, encoding: .utf8), !text.isEmpty else {
            throw NativePaymentBridgeError.invalidNativeOutput
        }
        return text
    }
    public func settlement() throws -> NoritoJSON { try NoritoJSON(data: projection(1)) }
    public func fees() throws -> NoritoJSON { try NoritoJSON(data: projection(2)) }
    /// Canonical evidence for independent verification; these bytes are not a receipt handle.
    public func executionEvidence() throws -> Data { try projection(3) }
    private func projection(_ kind: UInt8) throws -> Data { try owner.withHandle { try owner.driver.projection($0, kind: kind) } }
    public func close() throws { try owner.close() }
}

/// Independent receiver trust and a consecutive authenticated proof prefix.
public final class NativePaymentReceiver: @unchecked Sendable {
    private let owner: NativePaymentOwner
    public convenience init(signedGenesis: Data, pins: NoritoJSON, expectedIntent: NoritoJSON,
                            expectedTransactionHash: String? = nil, allocationBudgetBytes: UInt32 = 134_217_728,
                            accountChainDiscriminant: UInt16) throws {
        try self.init(signedGenesis: signedGenesis, pins: pins, expectedIntent: expectedIntent,
                      expectedTransactionHash: expectedTransactionHash, allocationBudgetBytes: allocationBudgetBytes,
                      accountChainDiscriminant: accountChainDiscriminant, driver: nativePaymentDriver())
    }
    init(signedGenesis: Data, pins: NoritoJSON, expectedIntent: NoritoJSON, expectedTransactionHash: String?,
         allocationBudgetBytes: UInt32, accountChainDiscriminant: UInt16, driver: NativePaymentDriver) throws {
        guard allocationBudgetBytes > 0, accountChainDiscriminant > 0,
              expectedTransactionHash.map({ (1...128).contains($0.utf8.count) }) ?? true else {
            throw NativePaymentBridgeError.invalidInput
        }
        let options = try NoritoJSON.fromJSONObject([
            "expected_transaction_hash": expectedTransactionHash.map { $0 as Any } ?? NSNull(),
            "allocation_budget_bytes": allocationBudgetBytes, "account_chain_discriminant": accountChainDiscriminant])
        owner = try NativePaymentOwner(driver.receiver(options: options.data,
            genesis: nativePaymentBound(signedGenesis, maximum: 8 * 1024 * 1024),
            pins: nativePaymentBound(pins.data, maximum: 1024 * 1024),
            intent: nativePaymentBound(expectedIntent.data, maximum: 1024 * 1024)), kind: .receiver, driver: driver)
    }
    /// Verify one bounded proof. There is no lifetime proof-count allowance to exhaust.
    public func verifyNext(_ proof: Data) throws -> NativePaymentOutcome { try verify(proof, execution: false) }
    public func verifyReceipt(_ executionEvidence: Data) throws -> NativePaymentOutcome { try verify(executionEvidence, execution: true) }
    private func verify(_ bytes: Data, execution: Bool) throws -> NativePaymentOutcome {
        let bytes = try nativePaymentBound(bytes, maximum: 36 * 1024 * 1024)
        let handle = try owner.withHandle { try owner.driver.verify($0, bytes: bytes, execution: execution) }
        return try NativePaymentOutcome(handle, driver: owner.driver)
    }
    public func close() throws { try owner.close() }
}

/// The original receiver-side durable credit decision, including notification deduplication.
public enum NativePaymentCreditStatus: UInt8, Sendable { case recorded = 0, alreadyRecordedNotificationPending = 1, alreadyRecordedAcknowledged = 2 }

/// Durable exactly-once customer credit under the original native verified receipt.
/// Deliver pending notifications separately, then acknowledge with the same receipt and mapping.
public final class NativePaymentInbox: @unchecked Sendable {
    private let owner: NativePaymentOwner
    public convenience init(path: String, allocationBudgetBytes: UInt32 = 134_217_728,
                            accountChainDiscriminant: UInt16) throws {
        try self.init(path: path, allocationBudgetBytes: allocationBudgetBytes,
                      accountChainDiscriminant: accountChainDiscriminant, driver: nativePaymentDriver())
    }
    init(path: String, allocationBudgetBytes: UInt32, accountChainDiscriminant: UInt16, driver: NativePaymentDriver) throws {
        guard !path.isEmpty, path.utf8.count <= 4096, allocationBudgetBytes > 0, accountChainDiscriminant > 0 else {
            throw NativePaymentBridgeError.invalidInput
        }
        let options = try NoritoJSON.fromJSONObject(["path": path, "allocation_budget_bytes": allocationBudgetBytes,
                                                    "account_chain_discriminant": accountChainDiscriminant])
        owner = try NativePaymentOwner(driver.inbox(options: options.data), kind: .inbox, driver: driver)
    }
    private func mapped<T>(_ receipt: NativePaymentVerifiedReceipt, customer: String, destination: String,
                           _ body: (UInt64, UInt64, Data, Data) throws -> T) throws -> T {
        guard owner.driver === receipt.owner.driver else { throw NativePaymentBridgeError.differentBinding }
        guard !customer.isEmpty, customer.utf8.count <= 1024, !destination.isEmpty, destination.utf8.count <= 16_384 else {
            throw NativePaymentBridgeError.invalidInput
        }
        return try owner.withHandle { inbox in
            try receipt.owner.withHandle { proof in try body(inbox, proof, Data(customer.utf8), Data(destination.utf8)) }
        }
    }
    public func credit(_ receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String) throws -> NativePaymentCreditStatus {
        let status = try mapped(receipt, customer: customer, destination: destinationAsset, owner.driver.credit)
        guard let result = NativePaymentCreditStatus(rawValue: status) else { throw NativePaymentBridgeError.invalidNativeOutput }
        return result
    }
    /// Canonical notification bytes, or authenticated absence. No managed balance mutation is performed.
    public func pendingNotification(_ receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String) throws -> Data? {
        try mapped(receipt, customer: customer, destination: destinationAsset, owner.driver.notification)
    }
    public func acknowledge(_ receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String) throws {
        try mapped(receipt, customer: customer, destination: destinationAsset, owner.driver.acknowledge)
    }
    public func close() throws { try owner.close() }
}
