import XCTest
@testable import IrohaSwift

final class NetworkIdTests: XCTestCase {
    private let literal =
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"

    func testCanonicalLiteralAndRawBytesRoundTrip() throws {
        let networkId = try NetworkId(literal: literal)
        XCTAssertEqual(networkId.literal, literal)
        XCTAssertEqual(networkId.bytes.count, NetworkId.byteCount)
        XCTAssertEqual(try NetworkId(bytes: networkId.bytes), networkId)
        XCTAssertEqual(try JSONDecoder().decode(NetworkId.self, from: JSONEncoder().encode(networkId)), networkId)
    }

    func testRetiredLabelsAndNoncanonicalLiteralsAreRejected() {
        for invalid in [
            "00000042",
            String(literal.dropFirst(5).prefix(64)),
            literal.lowercased(),
            String(literal.dropLast()) + "1",
        ] {
            XCTAssertThrowsError(try NetworkId(literal: invalid))
        }
    }

    func testRawBytesRequireExactMarkedHash() throws {
        let canonical = try NetworkId(literal: literal).bytes
        XCTAssertThrowsError(try NetworkId(bytes: Data(canonical.dropLast())))
        var unmarked = canonical
        unmarked[unmarked.count - 1] &= 0xFE
        XCTAssertThrowsError(try NetworkId(bytes: unmarked))
    }

    func testRawByteSliceChecksTheLastByteOfTheHash() throws {
        // The byte before the marker has the opposite low bit in both vectors.
        let invalid = Data([0xff] + Array(repeating: UInt8(3), count: 31) + [6]).dropFirst()
        XCTAssertThrowsError(try NetworkId(bytes: invalid)) { error in
            XCTAssertEqual(error as? NetworkIdError, .invalidRawBytes)
        }

        let hash = Data(repeating: 2, count: 31) + Data([7])
        for offset in [1, 64] {
            let valid = (Data(count: offset) + hash).dropFirst(offset)
            XCTAssertEqual(valid.startIndex, offset)
            let network = try NetworkId(bytes: valid)
            XCTAssertEqual(network, try NetworkId(bytes: hash))
            XCTAssertEqual(try NetworkId(literal: network.literal), network)
            XCTAssertEqual(network.bytes.startIndex, 0)
        }
    }
}
