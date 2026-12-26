import Foundation
import XCTest
@testable import IrohaSwift

/// Managed delegation and owner lifetime controls. These do not establish native payment settlement.
final class NativePaymentTests: XCTestCase {
    private func json(_ text: String = "{}") throws -> NoritoJSON { try NoritoJSON(data: Data(text.utf8)) }
    private func configuration() throws -> NativePaymentSessionConfiguration {
        try NativePaymentSessionConfiguration(networkId: TestNetworkIds.canonical, chainId: "payments",
            authority: "authority", accountChainDiscriminant: 753, toriiURL: "https://bank.example",
            signingAlgorithm: "ed25519", journals: "/pending", finalityCheckpoints: "/checkpoints")
    }
    private func session(_ driver: PaymentTestDriver) throws -> NativePaymentSession {
        try NativePaymentSession(configuration: configuration(), signedGenesis: Data([1]), pins: json(),
            softwareKey: Data([2]), bearerToken: Data([3]), finalityKey: Data(repeating: 4, count: 32),
            workQueue: DispatchQueue(label: "payment-test"), driver: driver)
    }
    private func operation(_ driver: PaymentTestDriver) throws -> NativePaymentOperation {
        try session(driver).payment(intent: json("{\"terms\":1}"), fees: json("{\"fees\":2}"))
    }

    func testStrictConfigurationAndOriginalInputsDelegated() throws {
        let driver = PaymentTestDriver()
        let session = try session(driver)
        let operation = try session.payment(intent: json("{\"terms\":1}"), fees: json("{\"fees\":2}"))
        XCTAssertEqual(try operation.id(), String(repeating: "a", count: 64))
        XCTAssertEqual(driver.input("genesis"), Data([1]))
        XCTAssertEqual(driver.input("key"), Data([2]))
        XCTAssertEqual(driver.input("token"), Data([3]))
        XCTAssertEqual(driver.input("finalityKey"), Data(repeating: 4, count: 32))
        XCTAssertEqual(driver.input("intent"), Data("{\"terms\":1}".utf8))
        XCTAssertEqual(driver.input("fees"), Data("{\"fees\":2}".utf8))
        let config = try XCTUnwrap(JSONSerialization.jsonObject(with: driver.input("config")) as? [String: Any])
        XCTAssertEqual(config["chain_id"] as? String, "payments")
        XCTAssertEqual(config["max_accepted_calls"] as? Int, 4)
        XCTAssertNil(config["key"]); XCTAssertNil(config["token"]); XCTAssertNil(config["finality_key"])
        try session.close(); try session.close(); try operation.close(); try operation.close()
        XCTAssertEqual(driver.closed(.session), 1); XCTAssertEqual(driver.closed(.operation), 1)
        XCTAssertThrowsError(try session.payment(intent: json(), fees: json()))
        XCTAssertThrowsError(try NativePaymentRunOptions(maxFinalityProofReads: 0))
    }

    func testInvalidFinalityKeysAreRefusedBeforeOpeningSession() throws {
        let driver = PaymentTestDriver()
        for key in [Data(), Data(repeating: 4, count: 31), Data(count: 32), Data(repeating: 4, count: 33)] {
            XCTAssertThrowsError(try NativePaymentSession(
                configuration: configuration(), signedGenesis: Data([1]), pins: json(),
                softwareKey: Data([2]), bearerToken: Data(), finalityKey: key,
                workQueue: DispatchQueue(label: "payment-test"), driver: driver
            )) { XCTAssertEqual($0 as? NativePaymentBridgeError, .invalidInput) }
        }
        XCTAssertTrue(driver.input("config").isEmpty)
    }

    func testDefaultObservationMatchesRustWithoutAuthorizingAnotherSubmission() async throws {
        let driver = PaymentTestDriver()
        let operation = try operation(driver)
        let observed = try await operation.recover(options: NativePaymentRunOptions())
        try observed.close()
        let wire = try XCTUnwrap(JSONSerialization.jsonObject(with: driver.input("options")) as? [String: Any])
        XCTAssertEqual(wire["observation_timeout_ms"] as? Int, 30_000)
        XCTAssertEqual(wire["poll_interval_ms"] as? Int, 500)
        XCTAssertEqual(wire["max_finality_proof_reads"] as? Int, 64)
        XCTAssertEqual(wire["retransmit_identical_bytes"] as? Bool, false)
        XCTAssertEqual(wire["retry_rejected_step"] as? Bool, false)
    }

    func testSubmitResumeRecoverUseExactActionsAndTypedOptions() async throws {
        let driver = PaymentTestDriver(); let operation = try operation(driver)
        let options = try NativePaymentRunOptions(observationTimeoutMilliseconds: 400, pollIntervalMilliseconds: 10,
                                                  maxFinalityProofReads: 3)
        let submitted = try await operation.submit(options: options); try submitted.close()
        let resumed = try await operation.resume(options: options); try resumed.close()
        let recovered = try await operation.recover(options: options); try recovered.close()
        XCTAssertEqual(driver.actions, [.submit, .resume, .recover])
        XCTAssertEqual(driver.closed(.call), 3); XCTAssertEqual(driver.closed(.outcome), 3)
        XCTAssertFalse(driver.waitedOnMain)
        let wire = try XCTUnwrap(JSONSerialization.jsonObject(with: driver.input("options")) as? [String: Any])
        XCTAssertEqual(wire["observation_timeout_ms"] as? Int, 400)
        XCTAssertEqual(wire["poll_interval_ms"] as? Int, 10)
        XCTAssertEqual(wire["max_finality_proof_reads"] as? Int, 3)
        do { _ = try await operation.resume(options: NativePaymentRunOptions(retryRejectedStep: true)); XCTFail("resume authorized new attempt") }
        catch { XCTAssertEqual(error as? NativePaymentBridgeError, .invalidInput) }
        do { _ = try await operation.recover(options: NativePaymentRunOptions(retransmitIdenticalBytes: true)); XCTFail("recover authorized submission") }
        catch { XCTAssertEqual(error as? NativePaymentBridgeError, .invalidInput) }
        XCTAssertEqual(driver.actions.count, 3)
    }

    func testCancellationWhileOperationIsBusyDoesNotStartAnotherCall() async throws {
        let driver = PaymentTestDriver()
        let operation = try operation(driver)
        let reading = expectation(description: "operation ID holds the operation lock")
        let finished = expectation(description: "operation ID read completed")
        let started = expectation(description: "second caller is submitting")
        let release = DispatchSemaphore(value: 0)
        driver.readingId = {
            reading.fulfill()
            return release.wait(timeout: .now() + 5) == .success
        }
        DispatchQueue.global().async {
            defer { finished.fulfill() }
            do { _ = try operation.id() } catch { XCTFail("operation ID read failed: \(error)") }
        }
        await fulfillment(of: [reading], timeout: 5)
        let options = try NativePaymentRunOptions()
        let submission = Task.detached {
            started.fulfill()
            return try await operation.submit(options: options)
        }
        await fulfillment(of: [started], timeout: 5)
        submission.cancel()
        release.signal()
        await fulfillment(of: [finished], timeout: 5)
        do { _ = try await submission.value; XCTFail("cancelled caller received an outcome") }
        catch { XCTAssertTrue(error is CancellationError) }
        XCTAssertTrue(driver.actions.isEmpty, "cancellation while waiting must not reserve a native call")
        XCTAssertEqual(driver.closed(.call), 0)
    }

    func testCancellationAndParentCloseRetainAcceptedWaitThenDisposeUnclaimedOutcome() async throws {
        let driver = PaymentTestDriver(); let session = try session(driver)
        let operation = try session.payment(intent: json(), fees: json())
        let entered = expectation(description: "native wait entered")
        let cancelled = expectation(description: "cancel signalled")
        driver.entered = { entered.fulfill() }; driver.cancelled = { cancelled.fulfill() }
        driver.gate = DispatchSemaphore(value: 0)
        defer { driver.gate?.signal() }
        let task = Task { try await operation.submit(options: NativePaymentRunOptions()) }
        await fulfillment(of: [entered], timeout: 5)
        try session.close(); try operation.close(); task.cancel()
        await fulfillment(of: [cancelled], timeout: 5)
        XCTAssertEqual(driver.closed(.call), 0, "cancellation cannot close the accepted wait")
        XCTAssertEqual(driver.closed(.outcome), 0)
        driver.gate?.signal()
        do { _ = try await task.value; XCTFail("cancelled caller received an unclaimed outcome") }
        catch { XCTAssertTrue(error is CancellationError) }
        XCTAssertEqual(driver.closed(.call), 1); XCTAssertEqual(driver.closed(.outcome), 1)
    }

    func testPreCancellationDoesNotAuthorizeNativeStartAndWaitErrorClosesCall() async throws {
        let driver = PaymentTestDriver(); let operation = try operation(driver)
        let ready = expectation(description: "task ready")
        let stream = AsyncStream<Void> { _ in }
        let task = Task {
            ready.fulfill()
            for await _ in stream {}
            return try await operation.submit(options: NativePaymentRunOptions())
        }
        await fulfillment(of: [ready], timeout: 5); task.cancel()
        do { _ = try await task.value; XCTFail("pre-cancel started payment") } catch { XCTAssertTrue(error is CancellationError) }
        XCTAssertTrue(driver.actions.isEmpty)
        driver.waitFailure = true
        do { _ = try await operation.submit(options: NativePaymentRunOptions()); XCTFail("failed wait succeeded") }
        catch { XCTAssertEqual(error as? NativePaymentBridgeError, .native(code: -3)) }
        XCTAssertEqual(driver.closed(.call), 1); XCTAssertEqual(driver.closed(.outcome), 0)
    }

    func testReceiptRequiresNativeHandleAndRetainsSameBindingForInbox() async throws {
        let driver = PaymentTestDriver(); let operation = try operation(driver)
        driver.receiptAvailable = false
        let rejected = try await operation.submit(options: NativePaymentRunOptions())
        XCTAssertNil(try rejected.receipt(), "informational has_receipt cannot create authority")
        XCTAssertEqual(try rejected.info().data, Data("{\"has_receipt\":true}".utf8))
        try rejected.close()
        driver.receiptAvailable = true
        let settled = try await operation.recover(options: NativePaymentRunOptions())
        let receipt = try XCTUnwrap(settled.receipt()); try settled.close()
        XCTAssertEqual(try receipt.transactionHash(), "hash")
        XCTAssertEqual(try receipt.settlement().data, Data("{}".utf8))
        XCTAssertEqual(try receipt.fees().data, Data("{}".utf8))
        XCTAssertEqual(try receipt.executionEvidence(), Data([9]))
        let inbox = try NativePaymentInbox(path: "/inbox", allocationBudgetBytes: 8192,
                                           accountChainDiscriminant: 753, driver: driver)
        XCTAssertEqual(try inbox.credit(receipt, customer: "customer", destinationAsset: "asset"), .recorded)
        driver.creditStatus = 1
        XCTAssertEqual(try inbox.credit(receipt, customer: "customer", destinationAsset: "asset"), .alreadyRecordedNotificationPending)
        XCTAssertEqual(try inbox.pendingNotification(receipt, customer: "customer", destinationAsset: "asset"), Data([8]))
        try inbox.acknowledge(receipt, customer: "customer", destinationAsset: "asset")
        driver.creditStatus = 2; driver.notificationAvailable = false
        XCTAssertEqual(try inbox.credit(receipt, customer: "customer", destinationAsset: "asset"), .alreadyRecordedAcknowledged)
        XCTAssertNil(try inbox.pendingNotification(receipt, customer: "customer", destinationAsset: "asset"))
        let foreign = try NativePaymentInbox(path: "/other", allocationBudgetBytes: 8192,
                                             accountChainDiscriminant: 753, driver: PaymentTestDriver())
        XCTAssertThrowsError(try foreign.credit(receipt, customer: "customer", destinationAsset: "asset")) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .differentBinding)
        }
        XCTAssertEqual(driver.lastMapping, ["customer", "asset"])
        try receipt.close()
        XCTAssertThrowsError(try inbox.credit(receipt, customer: "customer", destinationAsset: "asset"))
    }

    func testFullReturnDelegatesExactUnsignedExpiryAndRequiresNativeLinkedOwner() async throws {
        let driver = PaymentTestDriver(); driver.receiptAvailable = true
        let session = try session(driver)
        let payment = try session.payment(intent: json(), fees: json())
        XCTAssertNil(try payment.returnTerms())
        let paid = try await payment.submit(options: NativePaymentRunOptions())
        let original = try XCTUnwrap(paid.receipt()); try paid.close()
        let returned = try session.fullReturn(original: original, expiryHeight: "18446744073709551615", fees: json("{\"return_fee\":7}"))
        XCTAssertEqual(driver.input("returnExpiry"), Data("18446744073709551615".utf8))
        XCTAssertEqual(driver.input("returnFees"), Data("{\"return_fee\":7}".utf8))
        XCTAssertNotNil(try returned.returnTerms())
        let outcome = try await returned.submit(options: NativePaymentRunOptions())
        XCTAssertNil(try outcome.linkedReturn(), "informational JSON cannot produce a native link")
        driver.linkAvailable = true
        let link = try XCTUnwrap(outcome.linkedReturn()); try outcome.close(); try returned.close()
        let linkedOriginal = try link.original(); let reverse = try link.reverse()
        XCTAssertEqual(driver.linkSelections, [true, false])
        XCTAssertEqual(try link.link().data, Data("{\"original_network\":\"native\"}".utf8))
        let independentlyVerified = try NativePaymentVerifiedReturn.verify(original: original, reverse: reverse,
            expiryHeight: "18446744073709551615", fees: json("{\"return_fee\":7}"))
        XCTAssertEqual(driver.input("verifyReturnExpiry"), Data("18446744073709551615".utf8))
        XCTAssertEqual(driver.input("verifyReturnFees"), driver.input("returnFees"))
        try link.close(); try link.close(); try independentlyVerified.close()
        XCTAssertEqual(driver.closed(.linkedReturn), 2)
        XCTAssertEqual(try original.transactionHash(), "hash", "return leaves original success owned and usable")
        XCTAssertEqual(try linkedOriginal.transactionHash(), "hash", "child retains native binding after link closes")
        XCTAssertThrowsError(try link.original())
        try original.close(); try linkedOriginal.close(); try reverse.close()
    }

    func testReturnCannotCrossBindingsForgeRequiredOwnersOrHideNativeRefusal() async throws {
        let driver = PaymentTestDriver(); driver.receiptAvailable = true
        let payment = try operation(driver); let outcome = try await payment.submit(options: NativePaymentRunOptions())
        let original = try XCTUnwrap(outcome.receipt())
        let foreignDriver = PaymentTestDriver(); foreignDriver.receiptAvailable = true
        let foreignPayment = try operation(foreignDriver)
        let foreignOutcome = try await foreignPayment.submit(options: NativePaymentRunOptions())
        let foreign = try XCTUnwrap(foreignOutcome.receipt())
        XCTAssertThrowsError(try session(driver).fullReturn(original: foreign, expiryHeight: "12", fees: json())) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .differentBinding)
        }
        XCTAssertThrowsError(try NativePaymentVerifiedReturn.verify(original: original, reverse: foreign,
            expiryHeight: "12", fees: json())) { XCTAssertEqual($0 as? NativePaymentBridgeError, .differentBinding) }
        XCTAssertThrowsError(try session(driver).fullReturn(original: original,
            expiryHeight: String(repeating: "1", count: 21), fees: json()))
        driver.returnFailure = true
        // Same-owner input uses a single lock and still reaches the native term validator.
        XCTAssertThrowsError(try NativePaymentVerifiedReturn.verify(original: original, reverse: original,
            expiryHeight: "01", fees: json())) { XCTAssertEqual($0 as? NativePaymentBridgeError, .native(code: -1)) }
        XCTAssertEqual(driver.input("verifyReturnExpiry"), Data("01".utf8))
        driver.returnFailure = false; driver.linkAvailable = true; driver.missingLinkedReceipt = true
        let link = try XCTUnwrap(outcome.linkedReturn())
        XCTAssertThrowsError(try link.reverse()) { XCTAssertEqual($0 as? NativePaymentBridgeError, .invalidNativeOutput) }
        try original.close()
        XCTAssertThrowsError(try session(driver).fullReturn(original: original, expiryHeight: "12", fees: json()))
        try link.close(); try foreign.close(); try outcome.close(); try foreignOutcome.close()
    }

    func testIndependentReceiverHasNoLifetimeCounterAndBoundsBeforeDelegation() throws {
        let driver = PaymentTestDriver()
        let receiver = try NativePaymentReceiver(signedGenesis: Data([1]), pins: json("{\"trust\":1}"),
            expectedIntent: json("{\"expected\":2}"), expectedTransactionHash: "expected", allocationBudgetBytes: 8192,
            accountChainDiscriminant: 753, driver: driver)
        for index in 0..<65 { let result = try receiver.verifyNext(Data([UInt8(index)])); try result.close() }
        let result = try receiver.verifyReceipt(Data([9])); try result.close()
        XCTAssertEqual(driver.verifications, Array(repeating: false, count: 65) + [true])
        XCTAssertEqual(driver.input("receiverPins"), Data("{\"trust\":1}".utf8))
        XCTAssertEqual(driver.input("receiverIntent"), Data("{\"expected\":2}".utf8))
        XCTAssertThrowsError(try receiver.verifyNext(Data()))
        XCTAssertThrowsError(try nativePaymentBound(Data([1, 2]), maximum: 1))
        XCTAssertEqual(driver.verifications.count, 66)
        try receiver.close(); XCTAssertThrowsError(try receiver.verifyReceipt(Data([1])))
    }
}

/// Tests orchestration only; this driver cannot create a real verified Rust receipt.
private final class PaymentTestDriver: NativePaymentDriver, @unchecked Sendable {
    private let lock = NSLock()
    private var next: UInt64 = 1
    private var inputs: [String: Data] = [:]
    private var closeCounts: [NativePaymentOwnerKind: Int] = [:]
    private var originalActions: [NativePaymentAction] = []
    private var originalVerifications: [Bool] = []
    private var mapping: [String] = []
    private var main = false
    var entered: (() -> Void)?
    var readingId: (() -> Bool)?
    var cancelled: (() -> Void)?
    var gate: DispatchSemaphore?
    var waitFailure = false
    var receiptAvailable = false
    var linkAvailable = false
    var returnTermsAvailable = false
    var returnFailure = false
    var missingLinkedReceipt = false
    var linkSelections: [Bool] = []
    var creditStatus: UInt8 = 0
    var notificationAvailable = true
    private func new() -> UInt64 { lock.lock(); defer { lock.unlock() }; next += 1; return next }
    private func put(_ name: String, _ data: Data) { lock.lock(); defer { lock.unlock() }; inputs[name] = data }
    func input(_ name: String) -> Data { lock.lock(); defer { lock.unlock() }; return inputs[name] ?? Data() }
    func closed(_ kind: NativePaymentOwnerKind) -> Int { lock.lock(); defer { lock.unlock() }; return closeCounts[kind] ?? 0 }
    var actions: [NativePaymentAction] { lock.lock(); defer { lock.unlock() }; return originalActions }
    var verifications: [Bool] { lock.lock(); defer { lock.unlock() }; return originalVerifications }
    var waitedOnMain: Bool { lock.lock(); defer { lock.unlock() }; return main }
    var lastMapping: [String] { lock.lock(); defer { lock.unlock() }; return mapping }
    func session(config: Data, genesis: Data, pins: Data, key: Data, token: Data, finalityKey: Data) throws -> UInt64 {
        for (name, bytes) in [("config", config), ("genesis", genesis), ("pins", pins), ("key", key), ("token", token), ("finalityKey", finalityKey)] { put(name, bytes) }
        return new()
    }
    func payment(_ session: UInt64, intent: Data, fees: Data) throws -> UInt64 { put("intent", intent); put("fees", fees); return new() }
    func fullReturn(_ session: UInt64, original: UInt64, expiry: Data, fees: Data) throws -> UInt64 {
        put("returnExpiry", expiry); put("returnFees", fees)
        if returnFailure { throw NativePaymentBridgeError.native(code: -1) }
        returnTermsAvailable = true; return new()
    }
    func returnTerms(_ operation: UInt64) throws -> Data? {
        returnTermsAvailable ? Data("{\"intent\":{},\"fee_payment\":{},\"link\":{}}".utf8) : nil
    }
    func linkedReturn(_ outcome: UInt64) throws -> UInt64 { linkAvailable ? new() : 0 }
    func linkedReceipt(_ linked: UInt64, original: Bool) throws -> UInt64 {
        linkSelections.append(original); return missingLinkedReceipt ? 0 : new()
    }
    func returnLink(_ linked: UInt64) throws -> Data { Data("{\"original_network\":\"native\"}".utf8) }
    func verifyReturn(original: UInt64, reverse: UInt64, expiry: Data, fees: Data) throws -> UInt64 {
        put("verifyReturnExpiry", expiry); put("verifyReturnFees", fees)
        if returnFailure { throw NativePaymentBridgeError.native(code: -1) }
        return new()
    }
    func operationId(_ operation: UInt64) throws -> Data {
        if readingId?() == false { throw NativePaymentBridgeError.native(code: -100) }
        return Data(String(repeating: "a", count: 64).utf8)
    }
    func start(_ operation: UInt64, action: NativePaymentAction, options: Data) throws -> UInt64 {
        lock.lock(); originalActions.append(action); lock.unlock(); put("options", options); return new()
    }
    func wait(_ call: UInt64) throws -> UInt64 {
        lock.lock(); main = Thread.isMainThread; lock.unlock()
        entered?()
        if let gate { guard gate.wait(timeout: .now() + 10) == .success else { throw NativePaymentBridgeError.native(code: -100) } }
        if waitFailure { throw NativePaymentBridgeError.native(code: -3) }
        return new()
    }
    func cancel(_ call: UInt64) throws { cancelled?() }
    func info(_ outcome: UInt64) throws -> Data { Data("{\"has_receipt\":true}".utf8) }
    func receipt(_ outcome: UInt64) throws -> UInt64 { receiptAvailable ? new() : 0 }
    func projection(_ receipt: UInt64, kind: UInt8) throws -> Data {
        switch kind { case 0: return Data("hash".utf8); case 1, 2: return Data("{}".utf8); default: return Data([9]) }
    }
    func receiver(options: Data, genesis: Data, pins: Data, intent: Data) throws -> UInt64 {
        put("receiverOptions", options); put("receiverGenesis", genesis); put("receiverPins", pins); put("receiverIntent", intent); return new()
    }
    func verify(_ receiver: UInt64, bytes: Data, execution: Bool) throws -> UInt64 {
        lock.lock(); originalVerifications.append(execution); lock.unlock(); return new()
    }
    func inbox(options: Data) throws -> UInt64 { put("inboxOptions", options); return new() }
    private func mapped(_ customer: Data, _ destination: Data) {
        lock.lock(); defer { lock.unlock() }; mapping = [String(decoding: customer, as: UTF8.self), String(decoding: destination, as: UTF8.self)]
    }
    func credit(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> UInt8 { mapped(customer, destination); return creditStatus }
    func notification(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> Data? { mapped(customer, destination); return notificationAvailable ? Data([8]) : nil }
    func acknowledge(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws { mapped(customer, destination) }
    func close(_ handle: UInt64, kind: NativePaymentOwnerKind) throws { lock.lock(); defer { lock.unlock() }; closeCounts[kind, default: 0] += 1 }
}
