import CryptoKit
import Foundation
import XCTest
@testable import IrohaSwift

final class OneMemberWalletTransactionSignerV1Tests: XCTestCase {
    private func key() throws -> SigningKey {
        // Random test-only secret stays in memory and is never retained as authority.
        try SigningKey.ed25519(privateKey: Curve25519.Signing.PrivateKey().rawRepresentation)
    }
    private func wallet(_ members: [(Data, UInt16)], threshold: UInt16 = 1) throws -> String {
        let builder = MultisigPolicyBuilder().setThreshold(threshold)
        for (key, weight) in members { builder.addMember(algorithm: .ed25519, weight: weight, publicKey: key) }
        return try builder.buildAccountAddress().toI105(networkPrefix: 753)
    }
    private func fee() throws -> FeePaymentIntent {
        .authority(chargeLimits: [try FeeChargeLimit(kind: .nexus,
            assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", maxAmount: "1")], gasLimit: 100)
    }

    func testBundleWireExactlyMatchesNativeVerifiedOneMemberFinalizer() throws {
        XCTAssertTrue(NoritoNativeBridge.shared.isAvailable)
        let signer = try key(), reporter = try key()
        let authority = try wallet([(signer.publicKey(), 1)])
        let reporterId = try AccountAddress.fromAccount(publicKey: reporter.publicKey()).toI105(networkPrefix: 753)
        let network = try NetworkId(bytes: Data(repeating: 0x11, count: 32))
        let fee = try fee()
        let plan = try AccountReadPermissionMultisigV1(networkId: network, authority: authority,
            reportingAccount: reporterId, change: .grant, creationTimeMs: 123_450,
            feePayment: fee, feePaymentJSON: fee.canonicalJSONData())
        let signature = try signer.sign(plan.payloadHash())
        // This Native API builds MultisigSignatures and executes actual Rust
        // SignedTransaction.verify_signature before returning any golden bytes.
        let native = try plan.finalize(signature: signature)
        XCTAssertEqual(native.signedBytes.first, 1)
        var decoded = CanonicalNoritoReader(data: Data(native.signedBytes.dropFirst()))
        _ = try decoded.readCompactField() // exact Native primary wrapper
        let payload = try decoded.readCompactField()
        let nativeBundle = try decoded.readCompactField()
        XCTAssertEqual(decoded.remaining(), 0)
        let authorized = try XCTUnwrap(OneMemberWalletTransactionSignerV1.authorized(authority: authority, signingKey: signer))
        XCTAssertEqual(try OneMemberWalletTransactionSignerV1.encodeOptionalBundle(authorized, primarySignature: signature), nativeBundle)
        let candidate = try SingleInstructionSwiftNoritoEncoder.signedEnvelope(transactionPayload: payload,
            signature: signature, walletSigner: authorized)
        XCTAssertEqual(candidate.norito, native.signedBytes)
        XCTAssertEqual(candidate.transactionHash, native.transactionHash)
        XCTAssertNotNil(NoritoNativeBridge.shared.decodeSignedTransaction(candidate.norito))
        let inspected = try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            candidate.norito, context: "Native one-member golden")
        XCTAssertEqual(inspected.signerPublicKey, try signer.publicKey())
        XCTAssertEqual(inspected.transactionPayload, payload)
        let retained = try InstructionTransactionV1.envelope(payload: payload, signature: signature,
            ed25519PublicKey: signer.publicKey())
        XCTAssertEqual(retained.norito, native.signedBytes)
        XCTAssertEqual(retained.transactionHash, native.transactionHash)
        XCTAssertEqual(try InstructionTransactionV1.envelope(payload: payload, signature: signature).norito,
            native.signedBytes)
        var original = CanonicalNoritoReader(data: Data(native.signedBytes.dropFirst()))
        let primaryWrapper = try original.readCompactField()
        _ = try original.readCompactField()
        func withBundle(_ bytes: Data) -> Data {
            var writer = CompactNoritoWriter()
            writer.writeField(primaryWrapper); writer.writeField(payload); writer.writeField(bytes)
            return Data([1]) + writer.data
        }
        // Negative mutations of an actual Native-verified golden, not new
        // fabricated finality or an alternate transaction admission authority.
        let missing = withBundle(try OneMemberWalletTransactionSignerV1.encodeOptionalBundle(nil,
            primarySignature: signature))
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(missing,
            context: "missing wallet bundle"))
        let mismatched = withBundle(try OneMemberWalletTransactionSignerV1.encodeOptionalBundle(authorized,
            primarySignature: Data(repeating: 0x55, count: 64)))
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(mismatched,
            context: "different bundle primary"))
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            candidate.norito + Data([0]), context: "trailing byte"))
        let wrong = try key()
        XCTAssertThrowsError(try InstructionTransactionV1.envelope(payload: payload, signature: signature,
            ed25519PublicKey: wrong.publicKey()))
        XCTAssertThrowsError(try InstructionTransactionV1.envelope(payload: payload,
            signature: wrong.sign(plan.payloadHash())))
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.finalize(transactionPayload: payload,
            publicKey: wrong.publicKey(), signature: wrong.sign(plan.payloadHash())))
        XCTAssertThrowsError(try plan.finalize(signature: wrong.sign(plan.payloadHash())))
        XCTAssertThrowsError(try plan.finalize(signature: signer.sign(Data(repeating: 0x33, count: 32))))
    }

    func testDirectSignerKeepsExactWireAndNativeSignatureValidity() throws {
        let signer = try key(), recipient = try key()
        let authority = try AccountAddress.fromAccount(publicKey: signer.publicKey()).toI105(networkPrefix: 753)
        let destination = try AccountAddress.fromAccount(publicKey: recipient.publicKey()).toI105(networkPrefix: 753)
        let request = TransferRequest(networkId: try NetworkId(bytes: Data(repeating: 0x11, count: 32)),
            authority: authority, assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", quantity: "1",
            destination: destination, feePayment: try fee())
        let payload = try SwiftTransactionEncoder.transferPayload(transfer: request, creationTimeMs: 123_450)
        let signature = try signer.sign(IrohaHash.hash(payload))
        let direct = SingleInstructionSwiftNoritoEncoder.signedEnvelope(transactionPayload: payload, signature: signature)
        let candidate = try SwiftTransactionEncoder.encodeTransfer(transfer: request, signingKey: signer, creationTimeMs: 123_450)
        var signedReader = CanonicalNoritoReader(data: Data(candidate.norito.dropFirst()))
        let primaryWrapper = try signedReader.readCompactField()
        let actualPayload = try signedReader.readCompactField()
        let actualBundle = try signedReader.readCompactField()
        XCTAssertEqual(actualPayload, payload) // same exact network/authority/time/nonce/frame/fee
        XCTAssertEqual(actualBundle, Data([0]))
        XCTAssertEqual(signedReader.remaining(), 0)
        var primaryReader = CanonicalNoritoReader(data: primaryWrapper)
        var signatureReader = CanonicalNoritoReader(data: try primaryReader.readCompactField())
        XCTAssertEqual(primaryReader.remaining(), 0)
        XCTAssertEqual(try signatureReader.readUInt64LE(), 64)
        var actualPrimarySignature = Data()
        for _ in 0..<64 {
            let byte = try signatureReader.readCompactField()
            XCTAssertEqual(byte.count, 1)
            actualPrimarySignature.append(byte)
        }
        XCTAssertEqual(signatureReader.remaining(), 0)
        let verifier = try Curve25519.Signing.PublicKey(rawRepresentation: signer.publicKey())
        XCTAssertTrue(verifier.isValidSignature(signature, for: IrohaHash.hash(payload)))
        XCTAssertTrue(verifier.isValidSignature(actualPrimarySignature, for: IrohaHash.hash(payload)))
        // This platform's actual CryptoKit implementation can produce different
        // valid signatures for repeated calls. Preserve byte authority by using
        // the SAME actual primary for legacy encoder and Native finalizer.
        let samePrimaryLegacy = SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, signature: actualPrimarySignature)
        XCTAssertEqual(candidate.norito, samePrimaryLegacy.norito)
        XCTAssertNil(try OneMemberWalletTransactionSignerV1.authorized(authority: authority, signingKey: signer))
        let native = try NoritoNativeBridge.shared.finalizeDetachedTransactionScaffold(candidate.norito,
            publicKey: signer.publicKey(), signature: actualPrimarySignature)
        XCTAssertEqual(native.signedTransaction, candidate.norito)
        XCTAssertEqual(native.finalization.transactionHash, candidate.transactionHash)
        XCTAssertEqual(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            candidate.norito, context: "direct Native golden").signerPublicKey, try signer.publicKey())
        let firstNative = try NoritoNativeBridge.shared.finalizeDetachedTransactionScaffold(direct.norito,
            publicKey: signer.publicKey(), signature: signature)
        XCTAssertEqual(firstNative.signedTransaction, direct.norito)
        XCTAssertEqual(try InstructionTransactionV1.envelope(payload: payload, signature: signature).norito,
            firstNative.signedTransaction)
    }

    func testExactAliasNoOpDoesNotAuthorizeOrSignWalletTransaction() throws {
        let owner = try key(), unrelatedSigner = try key()
        let authority = try wallet([(owner.publicKey(), 1)])
        let network = try NetworkId(bytes: Data(repeating: 0x11, count: 32))
        let alias = try ResolvedAccountAliasV1(canonicalName: "merchant@paynet", dataspaceId: 7)
        let configuration = ConfigureAliasAutoRenew(target: .accountAlias(alias), expectedRevision: 4, config: nil)
        // Structural planner-codec test bytes, not a certified alias plan.
        let original = Data([5, 6, 7, 8])
        let plan = try AliasLifecycleTransactionPlanV1(body: AliasLifecycleTransactionPlanBodyV1(
            authority: authority, networkId: network,
            anchor: AliasPlanAnchorV1(blockHeight: 9, blockHash: network.literal),
            operation: .configureAutoRenew(configuration), disposition: .noOp,
            instruction: nil, quote: nil, totalsByAsset: [], warnings: [], blockers: [], validUntilMs: 60_000),
            planHash: AliasPlanVerifier.canonicalLifecycleHash(canonicalBodyNorito: original).hexEncodedString())
        let result = try SingleInstructionSwiftNoritoEncoder.encodeAliasLifecyclePlan(
            request: .autoRenew(AliasAutoRenewPlanRequestV1(configuration: configuration)),
            networkId: network, plan: plan, bodyEncoder: { _ in original }, creationTimeMs: 1,
            ttlMs: 100_000, feePayment: fee(), signingKey: unrelatedSigner,
            decodeAndReencode: { _, _ in throw OneMemberWalletTransactionErrorV1.unsupportedController })
        XCTAssertNil(result)
    }

    func testWrongMemberAndArbitraryPoliciesRefuse() throws {
        let signer = try key(), other = try key()
        let account = try wallet([(signer.publicKey(), 1)])
        XCTAssertThrowsError(try OneMemberWalletTransactionSignerV1.authorized(authority: account, signingKey: other)) { error in
            XCTAssertEqual(error as? OneMemberWalletTransactionErrorV1, .signerMismatch)
        }
        for account in [try wallet([(signer.publicKey(), 1), (other.publicKey(), 1)]),
                        try wallet([(signer.publicKey(), 2)])] {
            XCTAssertThrowsError(try OneMemberWalletTransactionSignerV1.authorized(authority: account, signingKey: signer)) { error in
                XCTAssertEqual(error as? OneMemberWalletTransactionErrorV1, .unsupportedController)
            }
        }
        let authorized = try XCTUnwrap(OneMemberWalletTransactionSignerV1.authorized(
            authority: try wallet([(signer.publicKey(), 1)]), signingKey: signer))
        for length in [0, 63, 65] {
            XCTAssertThrowsError(try OneMemberWalletTransactionSignerV1.encodeOptionalBundle(authorized,
                primarySignature: Data(repeating: 0x11, count: length)))
        }
    }
}
