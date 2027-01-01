import XCTest
@testable import IrohaSwift

final class DataHexTests: XCTestCase {
    func testAllByteValues() {
        let bytes = Data(UInt8.min...UInt8.max)
        let expected = bytes.map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(bytes.hexEncodedString(), expected)
        XCTAssertEqual(bytes.hexLowercased(), expected)
        XCTAssertEqual(bytes.hexUppercased(), expected.uppercased())
    }

    func testEmptyAndSlicedData() {
        let bytes = Data([0xff, 0x00, 0x0a, 0xb0, 0xcd, 0xff])
        let slice = bytes[1..<5]
        XCTAssertEqual(slice.startIndex, 1)
        XCTAssertEqual(slice.hexEncodedString(), "000ab0cd")
        XCTAssertEqual(slice.hexLowercased(), "000ab0cd")
        XCTAssertEqual(slice.hexUppercased(), "000AB0CD")
        for empty in [Data(), bytes[2..<2]] {
            XCTAssertEqual(empty.hexEncodedString(), "")
            XCTAssertEqual(empty.hexLowercased(), "")
            XCTAssertEqual(empty.hexUppercased(), "")
        }
    }

    func testMultihashKeepsLowercaseVarintsAndUppercasePayload() {
        let payload = Data(repeating: 0xab, count: 1952)
        XCTAssertEqual(
            CanonicalNorito.publicKeyMultihash(algorithm: .mlDsa, payload: payload),
            "ee01a00f" + String(repeating: "AB", count: payload.count)
        )
    }

    func testCanonicalRequestsUseLowercaseBodyDigest() throws {
        let body = Data("abc".utf8)
        let url = try XCTUnwrap(URL(string: "https://example.com/v1/attachments"))
        let expected = Data((
            "POST\n/v1/attachments\n\n" +
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        ).utf8)
        XCTAssertEqual(
            try CanonicalRequest.canonicalMessage(method: "post", path: "/v1/attachments", body: body),
            expected
        )
        XCTAssertEqual(
            try ToriiCanonicalRequest.canonicalRequestMessage(method: "post", url: url, body: body),
            expected
        )
    }
}
