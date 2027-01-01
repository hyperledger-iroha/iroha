import Foundation
import XCTest
@testable import IrohaSwift

final class PreparedTransferTests: XCTestCase {
    private let asset = "6TEAJqbb8oEPmLncoNiMRbLEK6tw"
    private let created: UInt64 = 1_797_425_901_411
    private let prefix: UInt16 = 369

    override func tearDown() {
        StubURLProtocol.handler = nil
        super.tearDown()
    }

    private func sdk(_ key: Keypair, authenticated: Bool = true) throws -> IrohaSDK {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [StubURLProtocol.self]
        let auth = try ToriiCanonicalRequestAuth(accountId: key.accountId(networkPrefix: prefix),
                                                 privateKey: key.privateKeyBytes)
        return IrohaSDK(
            baseURL: try XCTUnwrap(URL(string: "https://transfer.invalid")),
            session: URLSession(configuration: configuration),
            localSigningContext: ToriiLocalSigningContext(networkId: TestNetworkIds.canonical),
            canonicalRequestAuth: authenticated ? auth : nil,
            creationTimeProvider: { [created] in created }
        )
    }

    private func request(_ key: Keypair, network: NetworkId = TestNetworkIds.canonical,
                         amount: String = "1.2300", limits: [FeeChargeLimit] = []) throws -> TransferRequest {
        let recipient = try Keypair(privateKeyBytes: Data(repeating: 0x42, count: 32))
        return try TransferRequest(
            networkId: network, authority: key.accountId(networkPrefix: prefix), assetDefinitionId: asset,
            quantity: amount, destination: recipient.accountId(networkPrefix: prefix), description: " Café 42 ",
            feePayment: .authority(chargeLimits: limits, gasLimit: 1_000), ttlMs: 120_000, nonce: 91
        )
    }

    private func stubQuote(authority: String, gas: Int = 1_000) {
        let component = """
        {"kind":{"kind":"nexus","value":null},"asset_definition_id":"\(asset)","max_amount":"0.01715"}
        """
        let response = Data("""
        {
          "intent":{"payer":"authority","value":{"charge_limits":[\(component)],"gas_limit":\(gas)}},
          "observation":{"ledger_time_ms":\(created),"next_block_height":4,"route_dataspace_id":0},
          "components":[\(component)],"capacities":[],
          "decision":{"status":"accepted","value":{"debit_source":{"kind":"account","value":"\(authority)"},"program_revision":null}}
        }
        """.utf8)
        StubURLProtocol.handler = { request in
            let url = try XCTUnwrap(request.url)
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(url.path, "/v1/fees/quote")
            let header = try AccountAddress.fromI105(authority).canonicalHex()
            XCTAssertEqual(request.value(forHTTPHeaderField: "X-Iroha-Account"), header)
            let body = toriiClientTestBodyJSON(from: request)
            XCTAssertEqual(Set(body.keys), ["payload", "authority_witness"])
            let payload = try XCTUnwrap(body["payload"] as? [String: Any])
            XCTAssertEqual(payload["authority"] as? String, authority)
            let fee = try XCTUnwrap(payload["fee_payment"] as? [String: Any])
            let value = try XCTUnwrap(fee["value"] as? [String: Any])
            XCTAssertEqual((value["charge_limits"] as? [Any])?.count, 0)
            return (try XCTUnwrap(HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil,
                                                 headerFields: ["Content-Type": "application/json"])), response)
        }
    }

    func testPreparationReturnsExactSignedTransferWithoutSubmitting() async throws {
        let key = try Keypair.generate()
        let client = try sdk(key)
        stubQuote(authority: try key.accountId(networkPrefix: prefix))
        let prepared = try await client.prepareTransfer(request(key), keypair: key)
        let limit = try FeeChargeLimit(kind: .nexus, assetDefinitionId: asset, maxAmount: "0.01715")
        let expected = try client.buildSignedTransfer(
            transfer: request(key, amount: "1.23", limits: [limit]), keypair: key
        )
        XCTAssertEqual(prepared.chargeLimits, [limit])
        // Independent signatures can differ. Compare every other byte, including the witness.
        let normalized = try canonicalSignedTransactionUsingReferenceSignature(
            prepared.envelope, referenceWire: expected.norito
        )
        XCTAssertEqual(normalized, expected.norito)
        XCTAssertEqual(prepared.hashHex, expected.hashHex)
        try prepared.envelope.validateSubmissionHash()
    }

    func testPreparationRejectsChangedGasLimit() async throws {
        let key = try Keypair.generate()
        stubQuote(authority: try key.accountId(networkPrefix: prefix), gas: 1_001)
        do {
            _ = try await sdk(key).prepareTransfer(request(key), keypair: key)
            XCTFail("Accepted a different gas limit")
        } catch FeeQuoteValidationError.changedPayerOrGas {}
    }

    func testPreparationRejectsExistingChargeLimitsBeforeDispatch() async throws {
        let key = try Keypair.generate()
        let limit = try FeeChargeLimit(kind: .nexus, assetDefinitionId: asset, maxAmount: "0.01")
        StubURLProtocol.handler = { _ in
            XCTFail("A capped transfer must not be requoted")
            throw URLError(.unsupportedURL)
        }
        do {
            _ = try await sdk(key).prepareTransfer(request(key, limits: [limit]), keypair: key)
            XCTFail("Accepted a transfer with existing charge limits")
        } catch ToriiClientError.invalidPayload(let message) {
            XCTAssertTrue(message.contains("empty draft charge limits"))
        }
    }

    func testPreparationRejectsZeroAndMismatchedSignerBeforeDispatch() async throws {
        let key = try Keypair.generate()
        let client = try sdk(key)
        StubURLProtocol.handler = { _ in
            XCTFail("Unexpected request")
            throw URLError(.unsupportedURL)
        }
        do {
            _ = try await client.prepareTransfer(request(key, amount: "0.00"), keypair: key)
            XCTFail("Accepted a zero transfer")
        } catch ToriiClientError.invalidPayload {}
        do {
            _ = try await client.prepareTransfer(request(key), keypair: Keypair.generate())
            XCTFail("Accepted another account's signing key")
        } catch SwiftTransactionEncoderError.invalidInput(let message) {
            XCTAssertTrue(message.contains("transaction authority"))
        }
    }

    func testPreparationRejectsMissingCredentialsAndWrongNetworkBeforeDispatch() async throws {
        let key = try Keypair.generate()
        StubURLProtocol.handler = { _ in
            XCTFail("Unexpected request")
            throw URLError(.unsupportedURL)
        }
        for (authenticated, network) in [(false, TestNetworkIds.canonical), (true, TestNetworkIds.other)] {
            do {
                _ = try await sdk(key, authenticated: authenticated).prepareTransfer(
                    request(key, network: network), keypair: key
                )
                XCTFail("Expected a local precondition failure")
            } catch ToriiClientError.invalidPayload {}
        }
    }
}
