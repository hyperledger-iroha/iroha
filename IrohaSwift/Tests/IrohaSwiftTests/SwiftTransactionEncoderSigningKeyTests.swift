import XCTest
@testable import IrohaSwift

final class SwiftTransactionEncoderSigningKeyTests: XCTestCase {
    private static let fixtureAssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
    private static let fixturePrivateKeyHex =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"

    func testEd25519TransferWithSponsorProgramEncodes() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.supportsTransactions(using: .ed25519),
            "Ed25519 transaction encoder unavailable"
        )
        guard let privateKeyBytes = Data(hexString: Self.fixturePrivateKeyHex) else {
            try failRequiredNativeTestCapability("Invalid fixture private key")
        }
        let signingKey = try SigningKey.fromMultihashPrivateKey(privateKeyBytes)
        let authority = try AccountId.make(publicKey: try signingKey.publicKey(), algorithm: signingKey.algorithm.wireName)
        let sponsorKeypair = try Keypair(privateKeyBytes: Data(repeating: 0x12, count: 32))
        let sponsor = try AccountId.make(publicKey: sponsorKeypair.publicKey, algorithm: "ed25519")
        let programId = try FeeSponsorProgramId(sponsor: sponsor, name: "wallet_fx")
        let request = TransferRequest(networkId: TestNetworkIds.canonical,
                                      authority: authority,
                                      assetDefinitionId: Self.fixtureAssetDefinitionId,
                                      quantity: "2",
                                      destination: authority,
                                      feePayment: .sponsor(
                                          programId: programId,
                                          programRevision: 1,
                                          chargeLimits: [],
                                          gasLimit: nil
                                      ),
                                      ttlMs: 120)
        let envelope = try SwiftTransactionEncoder.encodeTransfer(transfer: request,
                                                                  signingKey: signingKey,
                                                                  creationTimeMs: 1_717_000_222)
        XCTAssertFalse(envelope.signedTransaction.isEmpty)
        XCTAssertFalse(envelope.transactionHash.isEmpty)
    }

    func testAigisSig2Sm3KeyEncodesTransfer() throws {
        let key = try SigningKey.native(algorithm: .aigisSig2Sm3,
                                        privateKey: Data((0..<32).map(UInt8.init)))
        let authority = try AccountId.makeI105(publicKey: key.publicKey(), algorithm: key.algorithm.wireName)
        let request = TransferRequest(networkId: TestNetworkIds.canonical,
                                      authority: authority,
                                      assetDefinitionId: Self.fixtureAssetDefinitionId,
                                      quantity: "1",
                                      destination: authority,
                                      feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                      ttlMs: 240)
        let envelope = try SwiftTransactionEncoder.encodeTransfer(transfer: request,
                                                                  signingKey: key,
                                                                  creationTimeMs: 1_717_000_123)
        XCTAssertGreaterThan(envelope.signedTransaction.count, AigisSig2Sm3.signatureLength)
        XCTAssertEqual(envelope.transactionHash.count, 32)
    }

    func testSm2SigningKeyEncodesTransfer() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.supportsTransactions(using: .sm2),
            "SM2 transaction encoder unavailable"
        )
        let seed = Data(repeating: 0x24, count: Sm2Keypair.privateKeyLength)
        let sm2Keypair = try Sm2Keypair.deriveFromSeed(seed: seed)
        let signingKey = SigningKey.sm2(sm2Keypair)
        guard let authority = try? AccountId.makeI105(
            publicKey: sm2Keypair.publicKey,
            algorithm: "sm2",
            distid: sm2Keypair.distid
        ) else {
            try failRequiredNativeTestCapability(
                "SM2 account-id encoding is unavailable in this build."
            )
        }
        let request = TransferRequest(networkId: TestNetworkIds.canonical,
                                      authority: authority,
                                      assetDefinitionId: Self.fixtureAssetDefinitionId,
                                      quantity: "5",
                                      destination: authority,
                                      description: nil,
                                      feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                      ttlMs: 120)
        let envelope = try SwiftTransactionEncoder.encodeTransfer(transfer: request,
                                                                  signingKey: signingKey,
                                                                  creationTimeMs: 1_717_000_000)
        XCTAssertFalse(envelope.signedTransaction.isEmpty)
        XCTAssertFalse(envelope.transactionHash.isEmpty)
    }

    func testSm2SigningKeyEncodesMint() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.supportsTransactions(using: .sm2),
            "SM2 transaction encoder unavailable"
        )
        let seed = Data(repeating: 0x33, count: Sm2Keypair.privateKeyLength)
        let sm2Keypair = try Sm2Keypair.deriveFromSeed(seed: seed)
        let signingKey = SigningKey.sm2(sm2Keypair)
        guard let authority = try? AccountId.makeI105(
            publicKey: sm2Keypair.publicKey,
            algorithm: "sm2",
            distid: sm2Keypair.distid
        ) else {
            try failRequiredNativeTestCapability(
                "SM2 account-id encoding is unavailable in this build."
            )
        }
        let request = MintRequest(networkId: TestNetworkIds.canonical,
                                  authority: authority,
                                  assetDefinitionId: Self.fixtureAssetDefinitionId,
                                  quantity: "42",
                                  destination: authority,
                                  feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                  ttlMs: 90)
        let envelope = try SwiftTransactionEncoder.encodeMint(request: request,
                                                              signingKey: signingKey,
                                                              creationTimeMs: 1_717_000_000)
        XCTAssertFalse(envelope.signedTransaction.isEmpty)
        XCTAssertFalse(envelope.transactionHash.isEmpty)
    }

    func testSecp256k1SigningKeyEncodesTransfer() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.supportsTransactions(using: .secp256k1),
            "secp256k1 transaction encoder is unavailable on this platform."
        )
        let privateKey = Data((1...Secp256k1Keypair.privateKeyLength).map(UInt8.init))
        let keypair = try Secp256k1Keypair(privateKey: privateKey)
        let signingKey = SigningKey.secp256k1(keypair)
        let authority = try AccountId.makeI105(publicKey: keypair.publicKey, algorithm: "secp256k1")
        let request = TransferRequest(networkId: TestNetworkIds.canonical,
                                      authority: authority,
                                      assetDefinitionId: Self.fixtureAssetDefinitionId,
                                      quantity: "7",
                                      destination: authority,
                                      feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                      ttlMs: 240)
        let envelope = try SwiftTransactionEncoder.encodeTransfer(transfer: request,
                                                                  signingKey: signingKey,
                                                                  creationTimeMs: 1_717_000_123)
        XCTAssertFalse(envelope.signedTransaction.isEmpty)
        XCTAssertFalse(envelope.transactionHash.isEmpty)
    }
}
