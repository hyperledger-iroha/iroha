import Foundation

#if canImport(Darwin)
/// Exact immutable function table from the SDK's authenticated bridge loader.
final class NativePaymentNativeDriver: NativePaymentDriver, @unchecked Sendable {
    private typealias Revision = @convention(c) () -> UInt32
    private typealias OpenSession = @convention(c) (
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt64>?
    ) -> Int32
    private typealias CreatePayment = @convention(c) (
        UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt64>?
    ) -> Int32
    private typealias FullReturn = @convention(c) (
        UInt64, UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt64>?
    ) -> Int32
    private typealias HandleResult = @convention(c) (UInt64, UnsafeMutablePointer<UInt64>?) -> Int32
    private typealias Start = @convention(c) (UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafeMutablePointer<UInt64>?) -> Int32
    private typealias Close = @convention(c) (UInt64) -> Int32
    private typealias Projection = @convention(c) (UInt64, UInt8, UnsafeMutablePointer<UInt64>?) -> Int32
    private typealias OpenReceiver = @convention(c) (
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt64>?
    ) -> Int32
    private typealias OpenInbox = @convention(c) (UnsafePointer<UInt8>?, CUnsignedLong, UnsafeMutablePointer<UInt64>?) -> Int32
    private typealias Credit = @convention(c) (
        UInt64, UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt8>?
    ) -> Int32
    private typealias Notification = @convention(c) (
        UInt64, UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong,
        UnsafeMutablePointer<UInt64>?
    ) -> Int32
    private typealias Acknowledge = @convention(c) (
        UInt64, UInt64, UnsafePointer<UInt8>?, CUnsignedLong, UnsafePointer<UInt8>?, CUnsignedLong
    ) -> Int32
    private typealias ReadBytes = @convention(c) (UInt64, UnsafeMutablePointer<UInt8>?, CUnsignedLong, UnsafeMutablePointer<CUnsignedLong>?) -> Int32

    private static let instance: Result<NativePaymentNativeDriver, Error> = Result { try NativePaymentNativeDriver() }
    static func loaded() throws -> NativePaymentNativeDriver { try instance.get() }
    private let sessionFn: OpenSession
    private let paymentFn: CreatePayment
    private let fullReturnFn: FullReturn
    private let verifyReturnFn: FullReturn
    private let returnTermsFn: HandleResult
    private let linkedReturnFn: HandleResult
    private let originalFn: HandleResult
    private let reverseFn: HandleResult
    private let linkFn: HandleResult
    private let idFn: HandleResult
    private let starts: [NativePaymentAction: Start]
    private let waitFn: HandleResult
    private let cancelFn: Close
    private let infoFn: HandleResult
    private let receiptFn: HandleResult
    private let projectionFn: Projection
    private let receiverFn: OpenReceiver
    private let proofFn: Start
    private let evidenceFn: Start
    private let inboxFn: OpenInbox
    private let creditFn: Credit
    private let notificationFn: Notification
    private let acknowledgeFn: Acknowledge
    private let readFn: ReadBytes
    private let closes: [NativePaymentOwnerKind: Close]

    private init() throws {
        func symbol<T>(_ name: String, as type: T.Type) throws -> T {
            guard let result = NoritoNativeBridge.shared.resolveNativeSymbol(
                name, as: type
            ) else { throw NativePaymentBridgeError.bridgeUnavailable }
            return result
        }
        let revision = try symbol("connect_norito_native_payment_revision_v1", as: Revision.self)
        guard revision() == 1 else { throw NativePaymentBridgeError.bridgeUnavailable }
        sessionFn = try symbol("connect_norito_native_payment_session_open_v1", as: OpenSession.self)
        paymentFn = try symbol("connect_norito_native_payment_operation_create_v1", as: CreatePayment.self)
        fullReturnFn = try symbol("connect_norito_native_payment_full_return_create_v1", as: FullReturn.self)
        verifyReturnFn = try symbol("connect_norito_native_payment_full_return_verify_v1", as: FullReturn.self)
        returnTermsFn = try symbol("connect_norito_native_payment_operation_return_terms_v1", as: HandleResult.self)
        linkedReturnFn = try symbol("connect_norito_native_payment_outcome_linked_return_v1", as: HandleResult.self)
        originalFn = try symbol("connect_norito_native_payment_linked_return_original_v1", as: HandleResult.self)
        reverseFn = try symbol("connect_norito_native_payment_linked_return_reverse_v1", as: HandleResult.self)
        linkFn = try symbol("connect_norito_native_payment_linked_return_link_v1", as: HandleResult.self)
        idFn = try symbol("connect_norito_native_payment_operation_id_v1", as: HandleResult.self)
        starts = [.submit: try symbol("connect_norito_native_payment_start_submit_v1", as: Start.self),
                  .resume: try symbol("connect_norito_native_payment_start_resume_v1", as: Start.self),
                  .recover: try symbol("connect_norito_native_payment_start_recover_v1", as: Start.self)]
        waitFn = try symbol("connect_norito_native_payment_call_wait_v1", as: HandleResult.self)
        cancelFn = try symbol("connect_norito_native_payment_call_cancel_v1", as: Close.self)
        infoFn = try symbol("connect_norito_native_payment_outcome_info_v1", as: HandleResult.self)
        receiptFn = try symbol("connect_norito_native_payment_outcome_receipt_v1", as: HandleResult.self)
        projectionFn = try symbol("connect_norito_native_payment_receipt_bytes_v1", as: Projection.self)
        receiverFn = try symbol("connect_norito_native_payment_receiver_open_v1", as: OpenReceiver.self)
        proofFn = try symbol("connect_norito_native_payment_receiver_verify_next_v1", as: Start.self)
        evidenceFn = try symbol("connect_norito_native_payment_receiver_receipt_v1", as: Start.self)
        inboxFn = try symbol("connect_norito_native_payment_inbox_open_v1", as: OpenInbox.self)
        creditFn = try symbol("connect_norito_native_payment_inbox_credit_v1", as: Credit.self)
        notificationFn = try symbol("connect_norito_native_payment_inbox_notification_v1", as: Notification.self)
        acknowledgeFn = try symbol("connect_norito_native_payment_inbox_acknowledge_v1", as: Acknowledge.self)
        readFn = try symbol("connect_norito_native_payment_bytes_read_v1", as: ReadBytes.self)
        closes = [
            .session: try symbol("connect_norito_native_payment_session_close_v1", as: Close.self),
            .operation: try symbol("connect_norito_native_payment_operation_close_v1", as: Close.self),
            .call: try symbol("connect_norito_native_payment_call_close_v1", as: Close.self),
            .outcome: try symbol("connect_norito_native_payment_outcome_close_v1", as: Close.self),
            .receipt: try symbol("connect_norito_native_payment_receipt_close_v1", as: Close.self),
            .inbox: try symbol("connect_norito_native_payment_inbox_close_v1", as: Close.self),
            .receiver: try symbol("connect_norito_native_payment_receiver_close_v1", as: Close.self),
            .bytes: try symbol("connect_norito_native_payment_bytes_close_v1", as: Close.self),
            .linkedReturn: try symbol("connect_norito_native_payment_linked_return_close_v1", as: Close.self),
        ]
    }
    private func check(_ status: Int32) throws {
        if status == -2 { throw NativePaymentBridgeError.closed }
        if status != 0 { throw NativePaymentBridgeError.native(code: status) }
    }
    private func borrow<T>(_ bytes: Data, _ body: (UnsafePointer<UInt8>?, CUnsignedLong) throws -> T) rethrows -> T {
        try bytes.withUnsafeBytes { raw in try body(raw.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(bytes.count)) }
    }
    private func returned(_ status: Int32, _ handle: UInt64, kind: NativePaymentOwnerKind, optional: Bool = false) throws -> UInt64 {
        if status != 0 {
            if handle != 0 { try? close(handle, kind: kind) }
            try check(status)
        }
        guard optional || handle != 0 else { throw NativePaymentBridgeError.invalidNativeOutput }
        return handle
    }
    private func output(_ body: (UnsafeMutablePointer<UInt64>) -> Int32) throws -> Data? {
        var handle: UInt64 = 0
        let status = body(&handle)
        defer { if handle != 0 { try? close(handle, kind: .bytes) } }
        try check(status)
        guard handle != 0 else { return nil }
        var needed: CUnsignedLong = 0
        let measured = readFn(handle, nil, 0, &needed)
        guard measured == 0 || (measured == -3 && needed > 0) else { try check(measured); throw NativePaymentBridgeError.invalidNativeOutput }
        guard needed <= 36 * 1024 * 1024 else { throw NativePaymentBridgeError.invalidNativeOutput }
        let count = Int(needed)
        var bytes = Data(count: count)
        var reported: CUnsignedLong = 0
        let copied = bytes.withUnsafeMutableBytes { raw in
            readFn(handle, raw.bindMemory(to: UInt8.self).baseAddress, CUnsignedLong(count), &reported)
        }
        try check(copied)
        guard reported == needed else { throw NativePaymentBridgeError.invalidNativeOutput }
        return bytes
    }
    private func requiredOutput(_ body: (UnsafeMutablePointer<UInt64>) -> Int32) throws -> Data {
        guard let bytes = try output(body) else { throw NativePaymentBridgeError.invalidNativeOutput }
        return bytes
    }
    func close(_ handle: UInt64, kind: NativePaymentOwnerKind) throws {
        guard let function = closes[kind] else { throw NativePaymentBridgeError.bridgeUnavailable }
        try check(function(handle))
    }
    func session(config: Data, genesis: Data, pins: Data, key: Data, token: Data, finalityKey: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(config) { c, cl in borrow(genesis) { g, gl in borrow(pins) { p, pl in
            borrow(key) { k, kl in borrow(token) { t, tl in borrow(finalityKey) { f, fl in
                sessionFn(c, cl, g, gl, p, pl, k, kl, t, tl, f, fl, &result)
            } } }
        } } }
        return try returned(status, result, kind: .session)
    }
    func payment(_ session: UInt64, intent: Data, fees: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(intent) { i, il in borrow(fees) { f, fl in paymentFn(session, i, il, f, fl, &result) } }
        return try returned(status, result, kind: .operation)
    }
    func fullReturn(_ session: UInt64, original: UInt64, expiry: Data, fees: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(expiry) { e, el in borrow(fees) { f, fl in fullReturnFn(session, original, e, el, f, fl, &result) } }
        return try returned(status, result, kind: .operation)
    }
    func verifyReturn(original: UInt64, reverse: UInt64, expiry: Data, fees: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(expiry) { e, el in borrow(fees) { f, fl in verifyReturnFn(original, reverse, e, el, f, fl, &result) } }
        return try returned(status, result, kind: .linkedReturn)
    }
    func returnTerms(_ operation: UInt64) throws -> Data? { try output { returnTermsFn(operation, $0) } }
    func linkedReturn(_ outcome: UInt64) throws -> UInt64 {
        var result: UInt64 = 0
        let status = linkedReturnFn(outcome, &result)
        return try returned(status, result, kind: .linkedReturn, optional: true)
    }
    func linkedReceipt(_ linked: UInt64, original: Bool) throws -> UInt64 {
        var result: UInt64 = 0
        let status = (original ? originalFn : reverseFn)(linked, &result)
        return try returned(status, result, kind: .receipt)
    }
    func returnLink(_ linked: UInt64) throws -> Data { try requiredOutput { linkFn(linked, $0) } }
    func operationId(_ operation: UInt64) throws -> Data { try requiredOutput { idFn(operation, $0) } }
    func start(_ operation: UInt64, action: NativePaymentAction, options: Data) throws -> UInt64 {
        guard let function = starts[action] else { throw NativePaymentBridgeError.bridgeUnavailable }
        var result: UInt64 = 0
        let status = borrow(options) { function(operation, $0, $1, &result) }
        return try returned(status, result, kind: .call)
    }
    func wait(_ call: UInt64) throws -> UInt64 {
        var result: UInt64 = 0
        let status = waitFn(call, &result)
        return try returned(status, result, kind: .outcome)
    }
    func cancel(_ call: UInt64) throws { try check(cancelFn(call)) }
    func info(_ outcome: UInt64) throws -> Data { try requiredOutput { infoFn(outcome, $0) } }
    func receipt(_ outcome: UInt64) throws -> UInt64 {
        var result: UInt64 = 0
        let status = receiptFn(outcome, &result)
        return try returned(status, result, kind: .receipt, optional: true)
    }
    func projection(_ receipt: UInt64, kind: UInt8) throws -> Data { try requiredOutput { projectionFn(receipt, kind, $0) } }
    func receiver(options: Data, genesis: Data, pins: Data, intent: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(options) { o, ol in borrow(genesis) { g, gl in borrow(pins) { p, pl in
            borrow(intent) { i, il in receiverFn(o, ol, g, gl, p, pl, i, il, &result) }
        } } }
        return try returned(status, result, kind: .receiver)
    }
    func verify(_ receiver: UInt64, bytes: Data, execution: Bool) throws -> UInt64 {
        var result: UInt64 = 0
        let function = execution ? evidenceFn : proofFn
        let status = borrow(bytes) { function(receiver, $0, $1, &result) }
        return try returned(status, result, kind: .outcome)
    }
    func inbox(options: Data) throws -> UInt64 {
        var result: UInt64 = 0
        let status = borrow(options) { inboxFn($0, $1, &result) }
        return try returned(status, result, kind: .inbox)
    }
    func credit(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> UInt8 {
        var result: UInt8 = 255
        let status = borrow(customer) { c, cl in borrow(destination) { d, dl in creditFn(inbox, receipt, c, cl, d, dl, &result) } }
        try check(status)
        guard result <= 2 else { throw NativePaymentBridgeError.invalidNativeOutput }
        return result
    }
    func notification(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws -> Data? {
        try output { result in borrow(customer) { c, cl in borrow(destination) { d, dl in notificationFn(inbox, receipt, c, cl, d, dl, result) } } }
    }
    func acknowledge(_ inbox: UInt64, receipt: UInt64, customer: Data, destination: Data) throws {
        let status = borrow(customer) { c, cl in borrow(destination) { d, dl in acknowledgeFn(inbox, receipt, c, cl, d, dl) } }
        try check(status)
    }
}
#endif
