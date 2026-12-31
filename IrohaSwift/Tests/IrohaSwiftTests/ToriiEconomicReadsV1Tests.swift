import CryptoKit
import Foundation
import XCTest
@testable import IrohaSwift

private final class EconomicReadProtocol: URLProtocol, @unchecked Sendable {
    struct Answer {
        var status = 200
        var headers: [String: String] = ["Content-Type": "application/x-norito"]
        var body: Data
        var url: URL?
    }

    final class Exchange: @unchecked Sendable {
        private let lock = NSLock()
        private var answer: Answer?
        private var requests: [URLRequest] = []
        func prepare(_ next: Answer) { lock.withLock { answer = next; requests.removeAll() } }
        func receive(_ request: URLRequest) -> Answer? { lock.withLock { requests.append(request); return answer } }
        func sent() -> [URLRequest] { lock.withLock { requests } }
    }

    static let exchange = Exchange()
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        guard let answer = Self.exchange.receive(request), let url = answer.url ?? request.url,
              let response = HTTPURLResponse(url: url, statusCode: answer.status, httpVersion: "HTTP/1.1",
                                             headerFields: answer.headers) else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .allowed)
        client?.urlProtocol(self, didLoad: answer.body)
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

/// Signed economic reads against frames produced by the Rust encoder.
final class ToriiEconomicReadsV1Tests: XCTestCase {
    private typealias Answer = EconomicReadProtocol.Answer

    private struct Fixture: Decodable {
        struct Read: Decodable {
            let name: String
            let path: String
            let record: String
            let frameHex: String
        }
        struct Foreign: Decodable {
            let name: String
            let identity: String
            let frameHex: String
        }
        let networkId: String
        let accountId: String
        let id: String
        let caseId: String
        let reads: [Read]
        let foreign: [Foreign]
    }

    private let fixture: Fixture = {
        let root = (0..<4).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        // The checked-in fixture is part of the test, so a missing file is a broken checkout.
        return try! decoder.decode(
            Fixture.self,
            from: Data(contentsOf: root.appendingPathComponent("fixtures/governance/economic_reads_v1.json")))
    }()
    private let seed = Data(repeating: 0x11, count: 32)

    private func frame(_ name: String) throws -> Data {
        let row = try XCTUnwrap(fixture.reads.first { $0.name == name })
        return try XCTUnwrap(Data(hexString: row.frameHex))
    }

    private func client(context: Bool = true) throws -> ToriiClient {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [EconomicReadProtocol.self]
        let network = try NetworkId(literal: fixture.networkId)
        return ToriiClient(
            baseURL: try XCTUnwrap(URL(string: "https://torii.example")),
            session: URLSession(configuration: configuration),
            localSigningContext: context ? ToriiLocalSigningContext(networkId: network) : nil)
    }

    private func read(_ name: String, _ answer: Answer, id: String? = nil, caseId: String? = nil,
                      account: String? = nil, context: Bool = true) async throws -> Data {
        EconomicReadProtocol.exchange.prepare(answer)
        let torii = try client(context: context)
        let auth = ToriiCanonicalRequestAuth(accountId: account ?? fixture.accountId, privateKey: seed)
        let id = id ?? fixture.id
        switch name {
        case "facility": return try await torii.getEconomicFacilityWireV1(facilityId: id, canonicalAuth: auth)
        case "mandate": return try await torii.getEconomicMandateWireV1(mandateId: id, canonicalAuth: auth)
        case "order": return try await torii.getEconomicOrderWireV1(orderId: id, canonicalAuth: auth)
        case "receipt": return try await torii.getEconomicReceiptWireV1(operationId: id, canonicalAuth: auth)
        case "petition":
            return try await torii.getEconomicPetitionWireV1(
                facilityId: id, caseId: caseId ?? fixture.caseId, canonicalAuth: auth)
        case "participation":
            return try await torii.getEconomicParticipationWireV1(facilityId: id, canonicalAuth: auth)
        case "own_participation":
            return try await torii.getOwnEconomicParticipationWireV1(facilityId: id, canonicalAuth: auth)
        default: throw URLError(.unsupportedURL)
        }
    }

    private func assertRefused(_ name: String, _ answer: Answer, _ expected: String, id: String? = nil,
                               caseId: String? = nil, account: String? = nil, context: Bool = true,
                               line: UInt = #line) async {
        do {
            _ = try await read(name, answer, id: id, caseId: caseId, account: account, context: context)
            XCTFail("\(name) accepted a bad answer or request", line: line)
        } catch ToriiClientError.invalidPayload(let message) {
            XCTAssertTrue(message.contains(expected), "\(name): \(message)", line: line)
        } catch {
            XCTFail("\(name): unexpected \(error)", line: line)
        }
    }

    func testEveryReadSignsItsExactPathAndReturnsTheOriginalFrame() async throws {
        XCTAssertEqual(fixture.reads.count, 7)
        let network = try NetworkId(literal: fixture.networkId)
        let publicKey = try Curve25519.Signing.PrivateKey(rawRepresentation: seed).publicKey
        for row in fixture.reads {
            let expected = try frame(row.name)
            let actual = try await read(row.name, Answer(body: expected))
            XCTAssertEqual(actual, expected)
            let sent = EconomicReadProtocol.exchange.sent()
            XCTAssertEqual(sent.count, 1)
            let request = try XCTUnwrap(sent.first)
            let url = try XCTUnwrap(request.url)
            XCTAssertEqual(request.httpMethod, "GET")
            XCTAssertEqual(url.absoluteString, "https://torii.example" + row.path)
            XCTAssertEqual(request.cachePolicy, .reloadIgnoringLocalCacheData)
            XCTAssertEqual(request.value(forHTTPHeaderField: "Accept"), "application/x-norito")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Accept-Encoding"), "identity")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Cache-Control"), "no-store")
            func header(_ name: String) throws -> String {
                try XCTUnwrap(request.value(forHTTPHeaderField: name))
            }
            let message = try ToriiCanonicalRequest.signatureMessage(
                networkId: network, method: "GET", url: url, body: nil,
                timestampMs: try XCTUnwrap(UInt64(try header(ToriiCanonicalRequest.headerTimestampMs))),
                nonce: try header(ToriiCanonicalRequest.headerNonce))
            let signature = try XCTUnwrap(
                Data(base64Encoded: try header(ToriiCanonicalRequest.headerSignature)))
            XCTAssertTrue(publicKey.isValidSignature(signature, for: message))
        }
    }

    func testAFrameForAnotherNetworkRecordCaseOrAccountIsRefused() async throws {
        XCTAssertEqual(fixture.foreign.count, 17)
        XCTAssertEqual(Set(fixture.foreign.filter { $0.identity == "account" }.map(\.name)),
                       ["facility", "own_participation"])
        XCTAssertEqual(Set(fixture.foreign.map(\.identity)), ["network", "subject", "case", "account"])
        for row in fixture.foreign {
            let body = try XCTUnwrap(Data(hexString: row.frameHex))
            await assertRefused(row.name, Answer(body: body),
                                row.identity == "network" ? "another network" : "another record")
        }
    }

    func testEveryOtherRecordTypeIsRefused() async throws {
        for expected in fixture.reads {
            for other in fixture.reads where other.name != expected.name {
                await assertRefused(expected.name, Answer(body: try frame(other.name)), "canonical frame")
            }
        }
    }

    func testDamagedFramesAreRefused() async throws {
        let order = try frame("order")
        let facility = try frame("facility")
        var flipped = order
        flipped[flipped.count - 1] ^= 1
        var otherLayout = order
        otherLayout[39] = 0
        for body in [flipped, otherLayout, order + Data([0]), Data(order.dropLast()), Data(order.prefix(20)),
                     Data(order.prefix(40)) + Data(count: 8) + order.dropFirst(40)] {
            await assertRefused("order", Answer(body: body), "canonical frame")
        }
        let unpadded = Data(facility.prefix(40)) + facility.dropFirst(48)
        await assertRefused("facility", Answer(body: unpadded), "canonical frame")
        let record = try XCTUnwrap(fixture.reads.first { $0.name == "order" }).record
        var payload = Data(order.dropFirst(40))
        payload[33] = 7
        await assertRefused(
            "order", Answer(body: noritoEncode(typeName: record, payload: payload, layout: .compact)), "block height")
    }

    func testIdentifiersAccountAndNetworkAreRequiredBeforeSending() async throws {
        let id = fixture.id
        for row in fixture.reads {
            let answer = Answer(body: try frame(row.name))
            for bad in [id.uppercased(), "0x" + id, id + " ", String(id.dropFirst(2)), id + "/me", "",
                        String(repeating: "\u{0660}", count: 32)] {
                await assertRefused(row.name, answer, "64 lowercase hexadecimal", id: bad)
                XCTAssertTrue(EconomicReadProtocol.exchange.sent().isEmpty)
            }
            await assertRefused(row.name, answer, "localSigningContext", context: false)
            XCTAssertTrue(EconomicReadProtocol.exchange.sent().isEmpty)
        }
        let petition = Answer(body: try frame("petition"))
        await assertRefused("petition", petition, "caseId", caseId: fixture.caseId.uppercased())
        await assertRefused("order", Answer(body: try frame("order")), "canonicalAuth.accountId",
                            account: "alice@universal")
        XCTAssertTrue(EconomicReadProtocol.exchange.sent().isEmpty)
    }

    func testTransformedRedirectedAndOversizedResponsesAreRefused() async throws {
        let order = try frame("order")
        let norito = "application/x-norito"
        let elsewhere = try XCTUnwrap(URL(string: "https://other.example/v1/gov/economics/orders/" + fixture.id))
        for (answer, expected) in [
            (Answer(headers: ["Content-Type": norito + "; v=1"], body: order), "Content-Type"),
            (Answer(headers: ["Content-Type": "application/json"], body: order), "Content-Type"),
            (Answer(headers: ["Content-Type": norito, "Content-Encoding": "br"], body: order), "Content-Encoding"),
            (Answer(headers: ["Content-Type": norito, "Content-Length": "32769"], body: order), "limit"),
            (Answer(headers: ["Content-Type": norito, "x-iroha-reject-code": "refused"], body: order), "rejection"),
            (Answer(body: Data()), "canonical frame"),
            (Answer(body: Data(count: 32 * 1024 + 1)), "limit"),
            (Answer(body: order, url: elsewhere), "does not match the request"),
        ] {
            await assertRefused("order", answer, expected)
        }
    }

    func testARefusalKeepsItsStatusAndIsSentOnce() async throws {
        for status in [403, 404, 503] {
            let answer = Answer(status: status, headers: ["Content-Type": "application/json"],
                                body: Data(#"{"code":"refused","message":"signer cannot read this record"}"#.utf8))
            do {
                _ = try await read("receipt", answer)
                XCTFail("accepted HTTP \(status)")
            } catch ToriiClientError.api(let error) {
                XCTAssertEqual(error.status, status)
                XCTAssertEqual(error.code, "refused")
            }
            XCTAssertEqual(EconomicReadProtocol.exchange.sent().count, 1)
        }
    }
}
