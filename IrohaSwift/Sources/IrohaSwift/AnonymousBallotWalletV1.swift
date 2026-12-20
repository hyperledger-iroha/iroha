import Foundation

/// A local preparation error. Native credentials and wallet paths are never rendered.
public enum AnonymousBallotWalletErrorV1: Error, Equatable {
    case bridgeUnavailable
    case invalidInput
    case refused
}

/// Trusted public inputs to ToriiClient.draftAnonymousParliamentInstructionV1 for .credentials.
public struct AnonymousBallotRegistrationV1: Sendable {
    public let instructionJSON: Data
    public let expectedFrame: Data
}

/// A single native preparation. Call finish or close off the UI thread. Another thread can
/// request cancellation during finish. The native registry synchronizes consumption and cleanup.
public final class AnonymousBallotJobV1<Output: Sendable>: Sendable {
    private let native: ParliamentWalletNative
    private let handle: Int64
    private let decode: @Sendable (Data) throws -> Output

    fileprivate init(_ native: ParliamentWalletNative, _ handle: Int64,
                     decode: @escaping @Sendable (Data) throws -> Output) throws {
        guard handle > 0 else { throw AnonymousBallotWalletErrorV1.refused }
        self.native = native
        self.handle = handle
        self.decode = decode
    }

    /// Consume the result once. Suppressed, failed and previously consumed jobs throw.
    public func finish() throws -> Output {
        let result = try native.output(maximum: 1_048_576) { native.finish(handle, $0, $1) }
        return try decode(result)
    }

    /// True if native publication was suppressed. Cancellation does not signal worker completion.
    @discardableResult public func cancel() -> Bool { native.cancel(handle) == 1 }

    /// Discard the handle. If another thread is finishing, also join that call before deleting files.
    public func close() { native.close(handle) }

    deinit { close() }
}

/// Local candidate wallet. Use one new private, backup-excluded directory per enrollment.
/// Authenticate the network, invitation and seal independently. Credentials, choice locks,
/// proving and mining stay in Rust. No method submits data or grants production authority.
public struct AnonymousBallotWalletV1: Sendable {
    public enum Choice: String, Sendable { case aye, nay, abstain }

    private let native: ParliamentWalletNative

    public init() throws { native = try ParliamentWalletNative() }

    /// Supply the I105 account, canonical body context and lowercase hexadecimal assignment.
    /// The public instruction and expected frame can be recovered by retrying the same enrollment.
    public func startRegistration(directory: URL, network: String, account: String,
                                  body: Data, assignmentHex: String) throws
        -> AnonymousBallotJobV1<AnonymousBallotRegistrationV1> {
        let job = try borrow(try location(directory)) { path, p in
            try borrow(text(network, 128)) { net, n in
                try borrow(text(account, 4096)) { owner, o in
                    try borrow(body, maximum: 163_840) { bytes, b in
                        try borrow(text(assignmentHex, 64)) { assignment, a in
                            native.register(path, p, net, n, owner, o, bytes, b, assignment, a)
                        }
                    }
                }
            }
        }
        return try AnonymousBallotJobV1(native, job) { json in
            let frame = try borrow(json) { bytes, count in
                try native.output(maximum: 164 * 1024) { native.frame(bytes, count, $0, $1) }
            }
            _ = try ToriiParliamentAPIV1.checkAnonymousDraft(
                .credentials, instruction: json, expectedFrame: frame
            )
            return AnonymousBallotRegistrationV1(instructionJSON: json, expectedFrame: frame)
        }
    }

    /// Show this complete text before requesting a choice and explicit acknowledgement.
    public func disclosure(network: String, authenticatedSeal: Data, currentBoard: Data) throws -> String {
        let data = try borrow(text(network, 128)) { net, n in
            try borrow(authenticatedSeal) { seal, s in
                try borrow(currentBoard) { board, b in
                    try native.output(maximum: 4096) { native.disclosure(net, n, seal, s, board, b, $0, $1) }
                }
            }
        }
        guard let value = String(data: data, encoding: .utf8) else {
            throw AnonymousBallotWalletErrorV1.refused
        }
        return value
    }

    /// Supply exactly the disclosure accepted by this voter. Cancellation retains the locked
    /// choice. Send a completed frame with AnonymousBallotClientV1 only after confirmation.
    /// Direct HTTP exposes network metadata.
    public func startBallot(directory: URL, network: String, authenticatedSeal: Data, currentBoard: Data,
                            choice: Choice, acknowledgedDisclosure: String) throws -> AnonymousBallotJobV1<Data> {
        let job = try borrow(try location(directory)) { path, p in
            try borrow(text(network, 128)) { net, n in
                try borrow(authenticatedSeal) { seal, s in
                    try borrow(currentBoard) { board, b in
                        try borrow(text(choice.rawValue, 7)) { vote, v in
                            try borrow(text(acknowledgedDisclosure, 4096)) { ack, a in
                                native.vote(path, p, net, n, seal, s, board, b, vote, v, ack, a)
                            }
                        }
                    }
                }
            }
        }
        return try AnonymousBallotJobV1(native, job) { data in
            guard data.count <= 262_144 else { throw AnonymousBallotWalletErrorV1.refused }
            return data
        }
    }

    private func location(_ directory: URL) throws -> Data {
        guard directory.isFileURL, directory.host == nil || directory.host == "" || directory.host == "localhost",
              directory.query == nil, directory.fragment == nil, directory.path.hasPrefix("/") else {
            throw AnonymousBallotWalletErrorV1.invalidInput
        }
        return try text(directory.path, 4096)
    }

    private func text(_ value: String, _ limit: Int) throws -> Data {
        guard value.utf8.count <= limit else { throw AnonymousBallotWalletErrorV1.invalidInput }
        return Data(value.utf8)
    }

    private func borrow<T>(_ value: Data, maximum: Int = 1_048_576,
                           _ action: (UnsafePointer<UInt8>, Int) throws -> T) throws -> T {
        guard !value.isEmpty, value.count <= maximum else { throw AnonymousBallotWalletErrorV1.invalidInput }
        return try value.withUnsafeBytes { raw in
            guard let ptr = raw.bindMemory(to: UInt8.self).baseAddress else {
                throw AnonymousBallotWalletErrorV1.invalidInput
            }
            return try action(ptr, value.count)
        }
    }
}

// Immutable pointers from the SDK's admitted bridge. All state and ownership remain in Rust.
private final class ParliamentWalletNative: @unchecked Sendable {
    typealias Input = UnsafePointer<UInt8>
    typealias Buffer = UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>
    typealias Length = UnsafeMutablePointer<Int>
    typealias Register = @convention(c) (Input, Int, Input, Int, Input, Int, Input, Int, Input, Int) -> Int64
    typealias Vote = @convention(c) (Input, Int, Input, Int, Input, Int, Input, Int, Input, Int, Input, Int) -> Int64
    typealias Disclosure = @convention(c) (Input, Int, Input, Int, Input, Int, Buffer, Length) -> Int32
    typealias Frame = @convention(c) (Input, Int, Buffer, Length) -> Int32
    typealias Finish = @convention(c) (Int64, Buffer, Length) -> Int32
    typealias Cancel = @convention(c) (Int64) -> Int32
    typealias Close = @convention(c) (Int64) -> Void
    typealias Free = @convention(c) (UnsafeMutablePointer<UInt8>?) -> Void

    let register: Register
    let vote: Vote
    let disclosure: Disclosure
    let frame: Frame
    let finish: Finish
    let cancel: Cancel
    let close: Close
    private let free: Free

    init() throws {
        #if canImport(Darwin)
        // A failed static bridge initialization can leave a process handle in scope.
        let bridge = NoritoNativeBridge.shared
        guard bridge.isAvailable else { throw AnonymousBallotWalletErrorV1.bridgeUnavailable }
        func symbol<T>(_ name: String, as type: T.Type) throws -> T {
            guard let function = bridge.resolveNativeSymbol(name, as: type) else {
                throw AnonymousBallotWalletErrorV1.bridgeUnavailable
            }
            return function
        }
        typealias Revision = @convention(c) () -> UInt32
        let revision = try symbol("connect_norito_parliament_wallet_revision_v1", as: Revision.self)
        guard revision() == 1 else { throw AnonymousBallotWalletErrorV1.bridgeUnavailable }
        register = try symbol("connect_norito_parliament_wallet_register_v1", as: Register.self)
        vote = try symbol("connect_norito_parliament_wallet_vote_v1", as: Vote.self)
        disclosure = try symbol("connect_norito_parliament_wallet_disclosure_v1", as: Disclosure.self)
        frame = try symbol("connect_norito_parliament_wallet_registration_frame_v1", as: Frame.self)
        finish = try symbol("connect_norito_parliament_wallet_finish_v1", as: Finish.self)
        cancel = try symbol("connect_norito_parliament_wallet_cancel_v1", as: Cancel.self)
        close = try symbol("connect_norito_parliament_wallet_close_v1", as: Close.self)
        free = try symbol("connect_norito_free", as: Free.self)
        #else
        throw AnonymousBallotWalletErrorV1.bridgeUnavailable
        #endif
    }

    func output(maximum: Int, _ action: (Buffer, Length) -> Int32) throws -> Data {
        var pointer: UnsafeMutablePointer<UInt8>?
        var count = 0
        let status = action(&pointer, &count)
        defer { free(pointer) }
        guard status == 0, let pointer, (1...maximum).contains(count) else {
            throw AnonymousBallotWalletErrorV1.refused
        }
        return Data(bytes: pointer, count: count)
    }
}
