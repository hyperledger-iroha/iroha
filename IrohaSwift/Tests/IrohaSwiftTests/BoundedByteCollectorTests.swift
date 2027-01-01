import XCTest
@testable import IrohaSwift

final class BoundedByteCollectorTests: XCTestCase {
    func testKeepsEveryByteAcrossChunkBoundaries() {
        let chunk = 16 * 1024
        for count in [0, 1, chunk - 1, chunk, chunk + 1, 3 * chunk + 7] {
            let expected = Data((0..<count).map { UInt8(truncatingIfNeeded: $0 &* 31) })
            var collector = BoundedByteCollector(maximumBytes: count)
            for byte in expected {
                XCTAssertTrue(collector.append(byte))
            }
            XCTAssertFalse(collector.append(0), "the byte past the limit must be refused")
            XCTAssertEqual(collector.finish(), expected)
        }
    }
}
