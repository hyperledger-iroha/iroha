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
        let preimage = try ConnectCrypto.buildApprovalPreimage(
            networkID: TestNetworkIds.canonical,
            sessionID: sessionID,
            appPublicKey: appPublicKey,
            walletCiphertext: walletCiphertext,
            accountID: accountID,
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
            permissions: nil,
            proof: nil,
            relayAuthHash: relayAuth,
            walletSignature: walletSignature
        ))

        func verify(networkID: NetworkId = TestNetworkIds.canonical,
                    accountID: String,
                    relayAuth: Data,
                    signature: Data,
                    algorithm: String = "ed25519") throws {
            try ConnectCrypto.verifyApprovalSignature(
                networkID: networkID,
                sessionID: sessionID,
                appPublicKey: appPublicKey,
                walletCiphertext: walletCiphertext,
                accountID: accountID,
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
        XCTAssertThrowsError(try verify(
            accountID: AccountId.makeI105(publicKey: otherKey.publicKey(), algorithm: otherKey.algorithm.wireName),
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
}
