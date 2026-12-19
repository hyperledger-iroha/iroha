import Foundation
import XCTest
@testable import IrohaSwift

final class SignedTransactionEnvelopeValidationTests: XCTestCase {
    private let sdk = IrohaSDK(baseURL: URL(string: "https://envelope-validation.example")!)

    private func fixture() throws -> (SignedTransactionEnvelope, String, Data) {
        let key = try Keypair(privateKeyBytes: Data(repeating: 0x35, count: 32))
        let authority = try AccountId.make(publicKey: key.publicKey, algorithm: "ed25519")
        let payload = try CanonicalUnsignedTransactionTestSupport.genericPayload(authority: authority)
        let envelope = try InstructionTransactionV1.envelope(
            payload: payload, signature: key.sign(InstructionTransactionV1.signingMessage(payload: payload)),
            ed25519PublicKey: key.publicKey
        )
        return (envelope, authority, payload)
    }

    func testExactEnvelopeWithOptionalRetainedPayloadAndCodableReopen() throws {
        let (original, authority, payload) = try fixture()
        for retainedPayload: Data? in [nil, payload] {
            let envelope = SignedTransactionEnvelope(norito: original.norito,
                signedTransaction: original.signedTransaction, payload: retainedPayload,
                transactionHash: original.transactionHash)
            let reopened = try JSONDecoder().decode(SignedTransactionEnvelope.self,
                from: JSONEncoder().encode(envelope))
            XCTAssertNoThrow(try sdk.requireCanonicalSignedEnvelope(envelope: reopened,
                expectedNetworkId: TestNetworkIds.canonical, expectedAuthority: authority))
        }
    }

    func testRejectsWrongNetworkAuthorityAndEveryRetainedFieldMismatch() throws {
        let (original, authority, payload) = try fixture()
        XCTAssertThrowsError(try sdk.requireCanonicalSignedEnvelope(envelope: original,
            expectedNetworkId: NetworkId(bytes: Data(repeating: 0x94, count: 32)),
            expectedAuthority: authority))
        let other = try AccountId.make(publicKey: Keypair(privateKeyBytes: Data(repeating: 0x36, count: 32)).publicKey, algorithm: "ed25519")
        XCTAssertThrowsError(try sdk.requireCanonicalSignedEnvelope(envelope: original,
            expectedNetworkId: TestNetworkIds.canonical, expectedAuthority: other))
        let candidates = [
            SignedTransactionEnvelope(norito: original.norito,
                signedTransaction: original.norito, payload: nil, transactionHash: original.transactionHash),
            SignedTransactionEnvelope(norito: original.norito,
                signedTransaction: original.signedTransaction + Data([0]), payload: nil,
                transactionHash: original.transactionHash),
            SignedTransactionEnvelope(norito: original.norito,
                signedTransaction: original.signedTransaction, payload: payload + Data([0]),
                transactionHash: original.transactionHash),
            SignedTransactionEnvelope(norito: original.norito,
                signedTransaction: original.signedTransaction, payload: nil,
                transactionHash: IrohaHash.hash(payload))
        ]
        for candidate in candidates {
            XCTAssertThrowsError(try sdk.requireCanonicalSignedEnvelope(envelope: candidate,
                expectedNetworkId: TestNetworkIds.canonical, expectedAuthority: authority))
        }
    }

    func testRejectsInvalidSignatureAndNoncanonicalWireEvenWithConsistentEnvelopeFields() throws {
        let (original, authority, payload) = try fixture()
        let key = try Keypair(privateKeyBytes: Data(repeating: 0x35, count: 32))
        let otherKey = try Keypair(privateKeyBytes: Data(repeating: 0x36, count: 32))
        let message = InstructionTransactionV1.signingMessage(payload: payload)
        // The SDK builders refuse to sign for a key that does not build the authority, so the
        // forgeries are assembled field by field.
        func wire(signature: Data, witnessKey: Data) -> Data {
            var transactionSignature = NoritoLayoutWriter(layout: .compact)
            transactionSignature.writeField(NoritoLayoutCodec.encodeConstVec(signature, layout: .compact))
            var signed = NoritoLayoutWriter(layout: .compact)
            signed.writeField(transactionSignature.data)
            signed.writeField(payload)
            signed.writeField(Data([0]))
            signed.writeField(AuthorityWitness.single(algorithm: .ed25519, publicKey: witnessKey).encode())
            return Data([1]) + signed.data
        }
        // The assembly is exact: the own key's wire is accepted.
        let own = wire(signature: try key.sign(message), witnessKey: key.publicKey)
        XCTAssertNoThrow(try sdk.requireCanonicalSignedEnvelope(
            envelope: SignedTransactionEnvelope(norito: own, signedTransaction: Data(own.dropFirst()),
                payload: payload, transactionHash: original.transactionHash),
            expectedNetworkId: TestNetworkIds.canonical, expectedAuthority: authority))
        // Another key's signature under the bound witness, and another key's witness with its
        // own valid signature, which does not build the authority.
        let forgedSignature = wire(signature: try otherKey.sign(message), witnessKey: key.publicKey)
        let forgedWitness = wire(signature: try otherKey.sign(message), witnessKey: otherKey.publicKey)
        for wire in [forgedSignature, forgedWitness, original.norito + Data([0]),
                     Data([2]) + original.signedTransaction] {
            let candidate = SignedTransactionEnvelope(norito: wire,
                signedTransaction: Data(wire.dropFirst()), payload: payload,
                transactionHash: original.transactionHash)
            XCTAssertThrowsError(try sdk.requireCanonicalSignedEnvelope(envelope: candidate,
                expectedNetworkId: TestNetworkIds.canonical, expectedAuthority: authority))
        }
    }
}
