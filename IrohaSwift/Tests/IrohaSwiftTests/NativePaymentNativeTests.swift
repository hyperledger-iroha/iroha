import Foundation
import XCTest
@testable import IrohaSwift

/// Requires the current authenticated C artifact and every payment export. Missing native support fails.
final class NativePaymentNativeTests: XCTestCase {
    func testActualNativeDriverLoadsCompleteSurfaceAndRejectsForgedReceiptHandles() throws {
        let driver = try nativePaymentDriver()
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let options = try NoritoJSON.fromJSONObject([
            "path": root.appendingPathComponent("inbox").path,
            "allocation_budget_bytes": 8192, "account_chain_discriminant": 753])
        let inbox = try driver.inbox(options: options.data)
        defer { try? driver.close(inbox, kind: .inbox) }
        XCTAssertGreaterThan(inbox, 0)
        XCTAssertThrowsError(try driver.close(inbox, kind: .receipt)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.receipt(inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.wait(inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.credit(inbox, receipt: inbox,
                                               customer: Data("customer".utf8), destination: Data("asset".utf8))) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        // Every new return export must resolve in the current artifact. A real
        // inbox handle cannot become a session, receipt, outcome or linked owner.
        let expiry = Data("18446744073709551615".utf8)
        let fees = Data("{}".utf8)
        XCTAssertThrowsError(try driver.fullReturn(inbox, original: inbox, expiry: expiry, fees: fees)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.returnTerms(inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.linkedReturn(inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        for original in [true, false] {
            XCTAssertThrowsError(try driver.linkedReceipt(inbox, original: original)) {
                XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
            }
        }
        XCTAssertThrowsError(try driver.returnLink(inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.verifyReturn(original: inbox, reverse: inbox, expiry: expiry, fees: fees)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.close(inbox, kind: .linkedReturn)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        XCTAssertThrowsError(try driver.fullReturn(0, original: 0, expiry: Data(repeating: 49, count: 21), fees: fees)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .native(code: -1))
        }
        XCTAssertThrowsError(try driver.verifyReturn(original: 0, reverse: 0, expiry: expiry,
                                                    fees: Data(repeating: 1, count: 1024 * 1024 + 1))) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .native(code: -1))
        }
        try driver.close(inbox, kind: .inbox)
        XCTAssertThrowsError(try driver.close(inbox, kind: .inbox)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
        let reopened = try driver.inbox(options: options.data)
        defer { try? driver.close(reopened, kind: .inbox) }
        XCTAssertGreaterThan(reopened, inbox)
        XCTAssertThrowsError(try driver.projection(inbox, kind: 3)) {
            XCTAssertEqual($0 as? NativePaymentBridgeError, .closed)
        }
    }
}
