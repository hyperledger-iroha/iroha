import XCTest
@testable import IrohaSwift

final class TransportSecurityTests: XCTestCase {
    func testRejectsInsecureCanonicalAuthHeaders() throws {
        let baseURL = try XCTUnwrap(URL(string: "http://example.com"))
        let targetURL = try XCTUnwrap(URL(string: "http://example.com/query"))
        let violation = IrohaTransportSecurity.httpViolation(
            context: "ToriiClient",
            baseURL: baseURL,
            targetURL: targetURL,
            headers: [
                "X-Iroha-Account": "alice",
                "X-Iroha-Signature": "deadbeef",
                "X-Iroha-Timestamp-Ms": "123",
                "X-Iroha-Nonce": "456"
            ],
            body: nil
        )
        XCTAssertEqual(
            violation,
            "ToriiClient refuses insecure transport over http; use https."
        )
    }

    func testRejectsEveryCredentialHeaderOverInsecureTransport() throws {
        let url = try XCTUnwrap(URL(string: "http://example.com/v1/accounts/onboard"))
        for name in ["Authorization", "X-API-Token", "X-Iroha-Onboarding-Token", "X-Iroha-Witness",
                     "X-Iroha-Operator-Public-Key", "X-Iroha-Operator-Timestamp-Ms",
                     "X-Iroha-Operator-Nonce", "X-Iroha-Operator-Signature"] {
            XCTAssertNotNil(
                IrohaTransportSecurity.httpViolation(context: "ToriiClient", baseURL: url, targetURL: url,
                                                     headers: [name: "secret"], body: nil),
                name
            )
        }
        XCTAssertNil(IrohaTransportSecurity.httpViolation(context: "ToriiClient", baseURL: url, targetURL: url,
                                                          headers: ["Accept": "application/json"], body: nil))
    }

    func testCredentialedTasksRefuseRedirects() throws {
        let origin = try XCTUnwrap(URL(string: "https://torii.example/v1/connect/ws"))
        let other = try XCTUnwrap(URL(string: "https://other.example/steal"))
        let response = try XCTUnwrap(HTTPURLResponse(url: origin, statusCode: 307, httpVersion: nil,
                                                     headerFields: ["Location": other.absoluteString]))
        let socket = URLSessionConnectWebSocketTask(
            session: .shared,
            request: URLRequest(url: try XCTUnwrap(URL(string: "wss://torii.example/v1/connect/ws")))
        )
        defer { socket.task.cancel() }
        let delegate = try XCTUnwrap(socket.task.delegate as? ToriiRejectRedirectTaskDelegate)
        var followed: URLRequest? = URLRequest(url: other)
        delegate.urlSession(.shared, task: socket.task, willPerformHTTPRedirection: response,
                            newRequest: URLRequest(url: other)) { followed = $0 }
        XCTAssertNil(followed)
    }

    func testRejectsInsecureSeedBody() throws {
        let baseURL = try XCTUnwrap(URL(string: "http://example.com"))
        let targetURL = try XCTUnwrap(URL(string: "http://example.com/confidential"))
        let body = #"{"seed_hex":"deadbeef"}"#.data(using: .utf8)
        let violation = IrohaTransportSecurity.httpViolation(
            context: "ToriiClient",
            baseURL: baseURL,
            targetURL: targetURL,
            headers: [:],
            body: body
        )
        XCTAssertEqual(
            violation,
            "ToriiClient refuses insecure transport over http; use https."
        )
    }

    func testDeriveConfidentialKeysetAcceptsSeedHexAndBase64() throws {
        let seedHex = String(repeating: "42", count: 32)
        let seedData = try XCTUnwrap(Data(hexString: seedHex))
        let fromHex = try ConfidentialKeyset.derive(seedHex: seedHex)
        let fromBase64 = try ConfidentialKeyset.derive(seedBase64: seedData.base64EncodedString())
        XCTAssertEqual(fromHex, fromBase64)
        XCTAssertEqual(fromHex.spendKey, seedData)
    }
}
