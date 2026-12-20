import XCTest
@testable import IrohaSwift

@available(iOS 15.0, macOS 12.0, *)
final class ConnectSessionEventStreamTests: XCTestCase {
    private let sessionID = Data(repeating: 0x11, count: 32)
    private let walletKey = Data(repeating: 0x22, count: 32)

    func testEventStreamYieldsCiphertextEnvelope() async throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto unavailable"
        )
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCodecAvailable,
            "NoritoBridge connect codec unavailable"
        )

        let expectedSignature = try Self.validEd25519Signature(message: "connect event stream")
        let frameBytes = try makeEncryptedSignResultFrame(sequence: 9,
                                                          sessionID: sessionID,
                                                          key: walletKey,
                                                          signature: expectedSignature)
        let stream = await eventStream(frame: frameBytes)
        var iterator = stream.makeAsyncIterator()
        let receivedEvent = try await iterator.next()
        let event = try XCTUnwrap(receivedEvent)
        if case .signResultOk(let signature) = event.payload {
            XCTAssertEqual(event.sequence, 9)
            XCTAssertEqual(event.direction, .walletToApp)
            XCTAssertEqual(signature.signature, expectedSignature)
        } else {
            XCTFail("Expected sign result event")
        }
        try await assertTransportClosed(&iterator)
    }

    func testEventStreamReportsClosureWithoutAFrameAndTerminates() async throws {
        let stream = await eventStream(frame: nil)
        var iterator = stream.makeAsyncIterator()
        try await assertTransportClosed(&iterator)
    }

    private func assertTransportClosed(
        _ iterator: inout AsyncThrowingStream<ConnectEvent, Error>.Iterator,
        file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        do {
            _ = try await iterator.next()
            XCTFail("Expected a closed transport error before any further event or normal end",
                    file: file, line: line)
        } catch ConnectSessionError.clientError(.closed) {
            // A thrown error terminates iteration. Do not poll a finished iterator.
            return
        }
    }

    private func eventStream(frame: Data?) async -> AsyncThrowingStream<ConnectEvent, Error> {
        let factory = ConnectWebSocketFactory { _ in FiniteFrameSocket(frame: frame) }
        let client = ConnectClient(url: URL(string: "wss://example.test")!,
                                   webSocketFactory: factory)
        await client.start()
        let keys = ConnectDirectionKeys(appToWallet: Data(repeating: 0x33, count: 32),
                                        walletToApp: walletKey)
        let session = ConnectSession(sessionID: sessionID,
                                     client: client,
                                     directionKeys: keys)
        return session.eventStream()
    }
}

/// Only the client actor touches this socket. Every receive completes, even
/// if the stream filters the only frame and immediately asks for another.
private final class FiniteFrameSocket: ConnectWebSocketTask {
    private var frame: Data?
    private var reportedClosure = false

    init(frame: Data?) {
        self.frame = frame
    }

    func resume() {}

    func send(data: Data, completion: @Sendable @escaping (Error?) -> Void) {
        XCTFail("An inbound event stream must not send frames")
        completion(ConnectClient.ClientError.closed)
    }

    func receive(completion: @Sendable @escaping (Result<Data, Error>) -> Void) {
        guard let frame else {
            XCTAssertFalse(reportedClosure, "No receive is allowed after transport closure")
            reportedClosure = true
            completion(.failure(ConnectClient.ClientError.closed))
            return
        }
        self.frame = nil
        completion(.success(frame))
    }

    func cancel(closeCode: ConnectCloseCode, reason: Data?) {
        frame = nil
    }
}

@available(iOS 15.0, macOS 12.0, *)
private func makeEncryptedSignResultFrame(sequence: UInt64,
                                          sessionID: Data,
                                          key: Data,
                                          signature: Data) throws -> Data {
    try ConnectEnvelopeCodec.encryptSignResultOk(sequence: sequence,
                                                 signature: signature,
                                                 algorithm: "ed25519",
                                                 key: key,
                                                 sessionID: sessionID,
                                                 direction: .walletToApp)
}

@available(iOS 15.0, macOS 12.0, *)
private extension ConnectSessionEventStreamTests {
    static func validEd25519Signature(message: String) throws -> Data {
        let signingKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x63, count: 32))
        return try signingKey.sign(Data(message.utf8))
    }
}
