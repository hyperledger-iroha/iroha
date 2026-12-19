import Foundation
import XCTest
@testable import IrohaSwift

final class BridgeAvailabilityTests: XCTestCase {
    private let canonicalAssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"

    override func tearDown() {
        NoritoNativeBridge.shared.overrideBridgeAvailabilityForTests(nil)
        NoritoNativeBridge.shared.overrideConnectCodecAvailabilityForTests(nil)
        super.tearDown()
    }

    func testConnectCodecUnavailableWhenBridgeDisabled() {
        NoritoNativeBridge.shared.overrideBridgeAvailabilityForTests(false)
        NoritoNativeBridge.shared.overrideConnectCodecAvailabilityForTests(false)

        XCTAssertThrowsError(try ConnectCodec.decode(Data())) { error in
            if case ConnectCodecError.bridgeUnavailable = error {
                return
            }
            XCTFail("expected bridgeUnavailable, got \(error)")
        }
    }

    func testSigningKeyTransferBindsWitnessWithBridgeAvailabilityDisabled() throws {
        let privateKey = Data(repeating: 1, count: 32)
        let keypair = try Keypair(privateKeyBytes: privateKey)
        let authority = try AccountId.make(publicKey: keypair.publicKey, algorithm: "ed25519")
        let signingKey = try SigningKey.ed25519(privateKey: privateKey)
        let request = TransferRequest(networkId: TestNetworkIds.canonical,
                                      authority: authority,
                                      assetDefinitionId: canonicalAssetDefinitionId,
                                      quantity: "1",
                                      destination: authority,
                                      description: nil,
                                      feePayment: .authority(chargeLimits: [], gasLimit: nil),
                                      ttlMs: nil)

        NoritoNativeBridge.shared.overrideBridgeAvailabilityForTests(false)

        XCTAssertFalse(NoritoNativeBridge.shared.isAvailable)
        let envelope = try SwiftTransactionEncoder.encodeTransfer(
            transfer: request,
            signingKey: signingKey,
            creationTimeMs: 123
        )
        let inspected = try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            envelope.norito, context: "signing key transfer"
        )
        XCTAssertEqual(inspected.signerPublicKey, keypair.publicKey)
        XCTAssertEqual(inspected.transactionPayload,
                       try SwiftTransactionEncoder.transferPayload(transfer: request, creationTimeMs: 123))
        XCTAssertEqual(envelope.signedTransaction, Data(envelope.norito.dropFirst()))
        XCTAssertCanonicalExternalEntrypointHash(envelope)
    }
}
