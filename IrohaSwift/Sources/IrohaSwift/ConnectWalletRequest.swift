import Foundation

/// A wallet launch request bound to the caller's configured network and node.
///
/// Parsing does not authenticate a user, grant permissions, derive direction keys, or open a socket.
/// The request consumes one native-decoded application `Open` before allowing the canonical
/// approval preimage to be built. Approval signing and user consent remain with the wallet.
///
/// A version 1 link carries the application key. A version 2 link, for QR codes, leaves it out: the key then comes from
/// `Open`, which is accepted only if the session identifier is the hash of the network, that key and the nonce.
public final class ConnectWalletRequest: @unchecked Sendable, CustomStringConvertible,
                                         CustomDebugStringConvertible, CustomReflectable {
    /// The exact session identifier derived from the launch network, app key and nonce.
    public let sessionID: Data
    /// Canonical unpadded base64url representation of `sessionID`.
    public let sid: String
    /// The configured network that the launch request matched.
    public let networkID: NetworkId
    /// The application key, or nil while a version 2 link still waits for its `Open`.
    public var appPublicKey: Data? {
        lock.lock()
        defer { lock.unlock() }
        return openedAppPublicKey ?? launchAppPublicKey
    }
    /// The nonzero, sixteen-byte nonce retained from the launch request.
    public let nonce: Data
    /// The configured HTTPS node that the launch request matched.
    public let baseURL: URL

    private let launchAppPublicKey: Data?
    private let token: String
    private let relayToken: String
    // All mutable state is protected by this lock; identity and credentials are immutable.
    private let lock = NSLock()
    private var openedAppPublicKey: Data?
    private var approvalPrepared = false

    private init(sessionID: Data, sid: String, networkID: NetworkId, launchAppPublicKey: Data?,
                 nonce: Data, baseURL: URL, token: String, relayToken: String) {
        self.sessionID = sessionID
        self.sid = sid
        self.networkID = networkID
        self.launchAppPublicKey = launchAppPublicKey
        self.nonce = nonce
        self.baseURL = baseURL
        self.token = token
        self.relayToken = relayToken
    }

    /// Parses the canonical wallet URI against independently configured network and node inputs.
    /// The URI may not replace either input. Tokens must use the same canonical encoding as a
    /// Torii session response, and parsing never puts them in an error or description.
    public static func parse(_ literal: String, expectedNetworkID: NetworkId,
                             baseURL: URL) throws -> ConnectWalletRequest {
        let query = try parseConnectLaunchQuery(literal)
        // The query grammar has already tied `app_pk` to version 1.
        guard query["v"] == "1" || query["v"] == "2", query["role"] == "wallet",
              query["network_id"] == expectedNetworkID.literal,
              query["node"] == baseURL.absoluteString else {
            throw ConnectSessionError.protocolViolation("Wallet launch context does not match the configured identity.")
        }
        guard let node = URLComponents(url: baseURL, resolvingAgainstBaseURL: false),
              node.scheme == "https", let host = node.host, !host.isEmpty,
              node.user == nil, node.password == nil, node.query == nil, node.fragment == nil else {
            throw ConnectSessionError.protocolViolation("Wallet launch requires a configured HTTPS node without credentials or query.")
        }
        guard let sid = query["sid"], let nonceLiteral = query["nonce"],
              let token = query["token"], let relayToken = query["relay"] else {
            throw ConnectSessionError.protocolViolation("Wallet launch is missing a required field.")
        }
        let sessionID = try decodeConnectBase64URL(sid, byteCount: 32, field: "sid")
        let appPublicKey = try query["app_pk"].map {
            try decodeConnectBase64URL($0, byteCount: 1184, field: "app_pk")
        }
        let nonce = try decodeConnectBase64URL(nonceLiteral, byteCount: 16, field: "nonce")
        _ = try decodeConnectBase64URL(token, byteCount: 32, field: "token")
        _ = try decodeConnectBase64URL(relayToken, byteCount: 32, field: "relay")
        if let appPublicKey {
            guard try ConnectCrypto.deriveSessionID(networkID: expectedNetworkID,
                                                   appPublicKey: appPublicKey, nonce: nonce) == sessionID else {
                throw ConnectSessionError.protocolViolation("Wallet launch SID does not match its network, app key and nonce.")
            }
        }
        let request = ConnectWalletRequest(sessionID: sessionID, sid: sid,
            networkID: expectedNetworkID, launchAppPublicKey: appPublicKey, nonce: nonce,
            baseURL: baseURL, token: token, relayToken: relayToken)
        // Apply the existing transport owner's credential policy before returning the request.
        _ = try request.makeWebSocketRequest()
        return request
    }

    /// Builds the canonical wallet-role request, retaining credentials only in its header.
    public func makeWebSocketRequest() throws -> URLRequest {
        try ConnectClient.makeWebSocketRequest(baseURL: baseURL, sid: sid,
                                               role: .wallet, token: token)
    }

    /// Decodes and consumes the one application-to-wallet sequence-one `Open` for this launch.
    /// Invalid inputs do not consume the request; a successfully accepted `Open` cannot replay.
    @discardableResult
    public func acceptOpen(_ bytes: Data) throws -> ConnectOpen {
        let frame = try ConnectCodec.decode(bytes)
        guard frame.sessionID == sessionID, frame.direction == .appToWallet, frame.sequence == 1,
              case .control(.open(let open)) = frame.kind,
              open.constraints.networkID == networkID,
              // No other key has this hash, whether or not the link carried the key.
              try ConnectCrypto.deriveSessionID(networkID: networkID, appPublicKey: open.appPublicKey,
                                                nonce: nonce) == sessionID else {
            throw ConnectSessionError.protocolViolation("Connect Open does not match the original wallet launch.")
        }
        lock.lock()
        defer { lock.unlock() }
        guard openedAppPublicKey == nil else {
            throw ConnectSessionError.protocolViolation("Connect Open was already accepted.")
        }
        openedAppPublicKey = open.appPublicKey
        return open
    }

    /// Builds the canonical approval preimage after this request has consumed its original Open.
    /// `accountPublicKey` is the approving account's key frame (`ConnectCrypto.accountPublicKeyFrame`).
    /// No signature, account authority, or approval is produced by this operation.
    public func buildApprovalPreimage(walletCiphertext: Data, accountID: String, accountPublicKey: Data,
                                      permissions: ConnectPermissions?, proof: ConnectSignInProof?) throws -> Data {
        lock.lock()
        let accepted = openedAppPublicKey
        lock.unlock()
        guard let appPublicKey = accepted else {
            throw ConnectSessionError.protocolViolation("Connect Open must be accepted before approval.")
        }
        return try ConnectCrypto.buildApprovalPreimage(networkID: networkID,
            sessionID: sessionID, appPublicKey: appPublicKey, walletCiphertext: walletCiphertext,
            accountID: accountID, accountPublicKey: accountPublicKey, permissions: permissions, proof: proof,
            relayAuthHash: ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: relayToken))
    }

    /// Verifies and encodes the one wallet-to-app sequence-one approval for this request.
    /// Signing and user consent happen outside this owner. Invalid signatures or codec failures
    /// do not consume approval; a returned frame is bound to this original launch exactly once.
    public func prepareApproval(_ approval: ConnectApprove) throws -> Data {
        lock.lock()
        defer { lock.unlock() }
        guard let appPublicKey = openedAppPublicKey, !approvalPrepared else {
            throw ConnectSessionError.protocolViolation("Approval requires one accepted Open and may be prepared once.")
        }
        try ConnectCrypto.verifyApprovalSignature(networkID: networkID, sessionID: sessionID,
            appPublicKey: appPublicKey, walletCiphertext: approval.walletCiphertext,
            accountID: approval.accountID, accountPublicKey: approval.accountPublicKey,
            permissions: approval.permissions, proof: approval.proof,
            relayAuthHash: ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: relayToken),
            walletSignature: approval.walletSignature)
        let bytes = try ConnectCodec.encode(ConnectFrame(sessionID: sessionID,
            direction: .walletToApp, sequence: 1, kind: .control(.approve(approval))))
        approvalPrepared = true
        return bytes
    }

    /// A credential-free diagnostic description.
    public var description: String { "ConnectWalletRequest(launch-bound)" }
    /// A credential-free debug description.
    public var debugDescription: String { description }
    /// Reflection exposes identity only, never the launch URI or bearer/relay credentials.
    public var customMirror: Mirror { Mirror(self, children: ["sid": sid, "networkID": networkID.literal]) }
}
