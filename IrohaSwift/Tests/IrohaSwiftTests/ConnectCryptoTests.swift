import XCTest
import CryptoKit
@testable import IrohaSwift

final class ConnectCryptoTests: XCTestCase {
    private func requireBridge() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isConnectCryptoAvailable,
            "NoritoBridge connect crypto symbols not linked"
        )
    }

    func testGenerateKeyPairProducesDeterministicLengths() throws {
        try requireBridge()
        let pair = try ConnectCrypto.generateKeyPair()
        XCTAssertEqual(pair.publicKey.count, 1184)
        XCTAssertEqual(pair.privateKey.count, 2400)

        let derivedPublic = try ConnectCrypto.publicKey(fromPrivateKey: pair.privateKey)
        XCTAssertEqual(derivedPublic, pair.publicKey)
    }

    func testDeriveDirectionKeysUsesBridge() throws {
        try requireBridge()
        let pair = try ConnectCrypto.generateKeyPair()
        let sessionID = Data(repeating: 0xAB, count: 32)

        let wallet = try ConnectCrypto.encapsulate(appPublicKey: pair.publicKey, sessionID: sessionID)
        let keys = try ConnectCrypto.decapsulate(privateKey: pair.privateKey, walletCiphertext: wallet.walletCiphertext, sessionID: sessionID)
        XCTAssertEqual(wallet.walletCiphertext.count, 1088)
        XCTAssertEqual(keys.appToWallet, wallet.keys.appToWallet)
        XCTAssertEqual(keys.walletToApp, wallet.keys.walletToApp)
        XCTAssertNotEqual(keys.appToWallet, keys.walletToApp)
        var changed = wallet.walletCiphertext
        changed[0] ^= 1
        XCTAssertNotEqual(try ConnectCrypto.decapsulate(privateKey: pair.privateKey, walletCiphertext: changed, sessionID: sessionID).appToWallet, keys.appToWallet)
        XCTAssertThrowsError(try ConnectCrypto.encapsulate(appPublicKey: Data(repeating: 1, count: 32), sessionID: sessionID))
        XCTAssertThrowsError(try ConnectCrypto.decapsulate(privateKey: Data(), walletCiphertext: changed, sessionID: sessionID))
        XCTAssertThrowsError(try ConnectCrypto.decapsulate(privateKey: pair.privateKey, walletCiphertext: Data(), sessionID: sessionID))
        XCTAssertThrowsError(try ConnectCrypto.decapsulate(privateKey: pair.privateKey, walletCiphertext: changed, sessionID: Data()))
    }

    func testRelayAuthHashUsesConnectDomain() throws {
        let sessionID = Data((0..<32).map(UInt8.init))
        var expectedInput = Data("iroha-connect|relay-auth|v1".utf8)
        expectedInput.append(sessionID)
        expectedInput.append(contentsOf: "relay-token".utf8)
        let expected = Data(SHA256.hash(data: expectedInput))

        XCTAssertEqual(try ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: "relay-token"), expected)
    }

    func testRelayAuthHashMatchesSharedFixture() throws {
        let sessionID = try XCTUnwrap(Data(hexString: "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"))
        XCTAssertEqual(
            try ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: "relay-token-vector").hexEncodedString(),
            "65de07a9c6110f16b6b7c64e63c71437d88d122344e1a67d2c932a16187cce2f"
        )
    }

    func testSessionIDBindsExactNetworkAppKeyAndNonce() throws {
        let appPublicKey = Data(repeating: 1, count: 1184)
        let nonce = Data((65...80).map(UInt8.init))
        let sid = try ConnectCrypto.deriveSessionID(
            networkID: TestNetworkIds.canonical,
            appPublicKey: appPublicKey,
            nonce: nonce
        )

        XCTAssertNotEqual(
            sid,
            try ConnectCrypto.deriveSessionID(
                networkID: TestNetworkIds.other,
                appPublicKey: appPublicKey,
                nonce: nonce
            )
        )
        var otherAppKey = appPublicKey
        otherAppKey[0] ^= 1
        XCTAssertNotEqual(
            sid,
            try ConnectCrypto.deriveSessionID(
                networkID: TestNetworkIds.canonical,
                appPublicKey: otherAppKey,
                nonce: nonce
            )
        )
        XCTAssertThrowsError(
            try ConnectCrypto.deriveSessionID(
                networkID: TestNetworkIds.canonical,
                appPublicKey: Data(repeating: 0, count: 1184),
                nonce: nonce
            )
        )
        XCTAssertThrowsError(
            try ConnectCrypto.deriveSessionID(
                networkID: TestNetworkIds.canonical,
                appPublicKey: appPublicKey,
                nonce: Data(repeating: 0, count: 16)
            )
        )
    }

    func testApprovalSignatureRejectsNetworkAccountRelayAndSignatureSubstitution() throws {
        let signingKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x42, count: 32))
        let accountID = try AccountId.makeI105(publicKey: signingKey.publicKey(), algorithm: signingKey.algorithm.wireName)
        let sessionID = Data((1...32).map(UInt8.init))
        let appPublicKey = Data(repeating: 0x22, count: 1184)
        let walletCiphertext = Data(repeating: 0x42, count: 1088)
        let relayAuth = try ConnectCrypto.relayAuthHash(
            sessionID: sessionID,
            relayToken: "relay-token"
        )
        let accountKey = try ConnectCrypto.accountPublicKeyFrame(
            algorithm: .ed25519, publicKey: signingKey.publicKey()
        )
        let preimage = try ConnectCrypto.buildApprovalPreimage(
            networkID: TestNetworkIds.canonical,
            sessionID: sessionID,
            appPublicKey: appPublicKey,
            walletCiphertext: walletCiphertext,
            accountID: accountID,
            accountPublicKey: accountKey,
            permissions: nil,
            proof: nil,
            relayAuthHash: relayAuth
        )
        let signature = try signingKey.sign(preimage)
        let walletSignature = ConnectWalletSignature(
            algorithm: "ed25519",
            signature: signature
        )

        XCTAssertNoThrow(try ConnectCrypto.verifyApprovalSignature(
            networkID: TestNetworkIds.canonical,
            sessionID: sessionID,
            appPublicKey: appPublicKey,
            walletCiphertext: walletCiphertext,
            accountID: accountID,
            accountPublicKey: accountKey,
            permissions: nil,
            proof: nil,
            relayAuthHash: relayAuth,
            walletSignature: walletSignature
        ))

        func verify(networkID: NetworkId = TestNetworkIds.canonical,
                    accountID: String,
                    accountPublicKey: Data? = nil,
                    relayAuth: Data,
                    signature: Data,
                    algorithm: String = "ed25519") throws {
            try ConnectCrypto.verifyApprovalSignature(
                networkID: networkID,
                sessionID: sessionID,
                appPublicKey: appPublicKey,
                walletCiphertext: walletCiphertext,
                accountID: accountID,
                accountPublicKey: accountPublicKey ?? accountKey,
                permissions: nil,
                proof: nil,
                relayAuthHash: relayAuth,
                walletSignature: ConnectWalletSignature(
                    algorithm: algorithm,
                    signature: signature
                )
            )
        }

        XCTAssertThrowsError(try verify(
            networkID: TestNetworkIds.other,
            accountID: accountID,
            relayAuth: relayAuth,
            signature: signature
        ))
        let otherKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x43, count: 32))
        let otherAccount = try AccountId.makeI105(
            publicKey: otherKey.publicKey(), algorithm: otherKey.algorithm.wireName
        )
        let otherAccountKey = try ConnectCrypto.accountPublicKeyFrame(
            algorithm: .ed25519, publicKey: otherKey.publicKey()
        )
        XCTAssertThrowsError(try verify(
            accountID: otherAccount,
            relayAuth: relayAuth,
            signature: signature
        ))
        // The substituted account with its own key: the key binds, the signature does not verify.
        XCTAssertThrowsError(try verify(
            accountID: otherAccount,
            accountPublicKey: otherAccountKey,
            relayAuth: relayAuth,
            signature: signature
        ))
        // The own account with a key that does not build it.
        XCTAssertThrowsError(try verify(
            accountID: accountID,
            accountPublicKey: otherAccountKey,
            relayAuth: relayAuth,
            signature: signature
        ))
        // A key frame with a trailing byte is not canonical.
        XCTAssertThrowsError(try verify(
            accountID: accountID,
            accountPublicKey: accountKey + Data([0]),
            relayAuth: relayAuth,
            signature: signature
        ))
        XCTAssertThrowsError(try verify(
            accountID: accountID,
            relayAuth: ConnectCrypto.relayAuthHash(
                sessionID: sessionID,
                relayToken: "other-relay"
            ),
            signature: signature
        ))
        var forged = signature
        forged[0] ^= 1
        XCTAssertThrowsError(try verify(
            accountID: accountID,
            relayAuth: relayAuth,
            signature: forged
        ))
        XCTAssertThrowsError(try verify(
            accountID: accountID,
            relayAuth: relayAuth,
            signature: signature,
            algorithm: "Ed25519"
        ))
    }

    func testApprovalKeyFrameIsTheCanonicalPublicKeyFrameInThePreimage() throws {
        let signingKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x42, count: 32))
        let publicKey = try signingKey.publicKey()
        let accountKey = try ConnectCrypto.accountPublicKeyFrame(algorithm: .ed25519, publicKey: publicKey)
        // `norito::encode_canonical(&PublicKey)`: the compact-layout header of
        // `iroha_crypto::PublicKey`, then its `ConstVec<u8>` of the algorithm tag and key: the
        // u64 count 33, then every byte framed as `[len = 1][byte]` (varint length).
        var payload = Data([0x21, 0, 0, 0, 0, 0, 0, 0])
        for byte in [SigningAlgorithm.ed25519.noritoDiscriminant] + Array(publicKey) {
            payload.append(contentsOf: [1, byte])
        }
        XCTAssertEqual(payload.count, 8 + 2 * 33)
        XCTAssertEqual(accountKey.count, NoritoHeader.encodedLength + payload.count)
        XCTAssertEqual(accountKey.prefix(4), NoritoHeader.magic)
        XCTAssertEqual(Array(accountKey[6..<22]), noritoSchemaHash(forTypeName: "iroha_crypto::PublicKey"))
        XCTAssertEqual(accountKey[39], NoritoHeader.compactLen)
        XCTAssertEqual(accountKey.suffix(payload.count), payload)
        let decoded = try XCTUnwrap(ConnectCrypto.decodeAccountPublicKeyFrame(accountKey))
        XCTAssertEqual(decoded.algorithm, .ed25519)
        XCTAssertEqual(decoded.publicKey, publicKey)
        XCTAssertNil(ConnectCrypto.decodeAccountPublicKeyFrame(accountKey + Data([0])))
        XCTAssertNil(ConnectCrypto.decodeAccountPublicKeyFrame(Data(accountKey.dropLast())))
        // The raw `u64 count || tag || key` form is not the `PublicKey` frame.
        var raw = Data([0x21, 0, 0, 0, 0, 0, 0, 0, SigningAlgorithm.ed25519.noritoDiscriminant])
        raw.append(publicKey)
        XCTAssertNil(ConnectCrypto.decodeAccountPublicKeyFrame(
            noritoEncode(typeName: "iroha_crypto::PublicKey", payload: raw, layout: .compact)
        ))
        // Nor are the Approve control field's zero-flag bytes (8-byte element prefixes, 305 bytes)
        // or the bare tagged key: the preimage and the decode binding take only the frame.
        var zeroFlag = Data([0x21, 0, 0, 0, 0, 0, 0, 0])
        for byte in [SigningAlgorithm.ed25519.noritoDiscriminant] + Array(publicKey) {
            zeroFlag.append(contentsOf: [1, 0, 0, 0, 0, 0, 0, 0, byte])
        }
        XCTAssertEqual(zeroFlag.count, 305)
        XCTAssertNil(ConnectCrypto.decodeAccountPublicKeyFrame(zeroFlag))
        XCTAssertNil(ConnectCrypto.decodeAccountPublicKeyFrame(
            Data([SigningAlgorithm.ed25519.noritoDiscriminant]) + publicKey
        ))
        XCTAssertThrowsError(try ConnectCrypto.accountPublicKeyFrame(
            algorithm: .ed25519, publicKey: Data(repeating: 0, count: 31)
        ))

        let accountID = try AccountId.makeI105(publicKey: publicKey, algorithm: signingKey.algorithm.wireName)
        let sessionID = Data((1...32).map(UInt8.init))
        let preimage = try ConnectCrypto.buildApprovalPreimage(
            networkID: TestNetworkIds.canonical,
            sessionID: sessionID,
            appPublicKey: Data(repeating: 0x22, count: 1184),
            walletCiphertext: Data(repeating: 0x42, count: 1088),
            accountID: accountID,
            accountPublicKey: accountKey,
            permissions: nil,
            proof: nil,
            relayAuthHash: try ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: "relay-token")
        )
        // The key follows `account_id` as one tagged field: u16 tag length, tag, u64 value length.
        var tagged = Data([UInt8("account_public_key".utf8.count), 0])
        tagged.append(Data("account_public_key".utf8))
        tagged.append(contentsOf: withUnsafeBytes(of: UInt64(accountKey.count).littleEndian, Array.init))
        tagged.append(accountKey)
        XCTAssertNotNil(preimage.range(of: tagged))
        let otherKey = try SigningKey.ed25519(privateKey: Data(repeating: 0x43, count: 32))
        XCTAssertThrowsError(try ConnectCrypto.buildApprovalPreimage(
            networkID: TestNetworkIds.canonical,
            sessionID: sessionID,
            appPublicKey: Data(repeating: 0x22, count: 1184),
            walletCiphertext: Data(repeating: 0x42, count: 1088),
            accountID: accountID,
            accountPublicKey: try ConnectCrypto.accountPublicKeyFrame(
                algorithm: .ed25519, publicKey: otherKey.publicKey()
            ),
            permissions: nil,
            proof: nil,
            relayAuthHash: try ConnectCrypto.relayAuthHash(sessionID: sessionID, relayToken: "relay-token")
        ))
    }
}
