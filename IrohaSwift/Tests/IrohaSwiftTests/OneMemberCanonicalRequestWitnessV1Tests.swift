import CryptoKit
import Foundation
import XCTest
@testable import IrohaSwift

final class OneMemberCanonicalRequestWitnessV1Tests: XCTestCase {
    private func key() throws -> SigningKey {
        try SigningKey.ed25519(privateKey: Curve25519.Signing.PrivateKey().rawRepresentation)
    }
    private func wallet(_ key: SigningKey, second: SigningKey? = nil) throws -> String {
        let builder = MultisigPolicyBuilder().setThreshold(1)
            .addMember(algorithm: .ed25519, weight: 1, publicKey: try key.publicKey())
        if let second { builder.addMember(algorithm: .ed25519, weight: 1, publicKey: try second.publicKey()) }
        return try builder.buildAccountAddress().toI105(networkPrefix: 753)
    }
    private var network: NetworkId { get throws { try NetworkId(bytes: Data(repeating: 0x11, count: 32)) } }
    private let url = URL(string: "https://torii.example/v1/validation-fee/policy/current/proof")!

    func testActualNativeWitnessUsesOnlyAccountAndWitnessHeaders() throws {
        let signer = try key(), account = try wallet(signer)
        var calls = 0
        let headers = try ToriiCanonicalRequest.buildOneMemberWitnessHeaders(method: "POST", url: url,
            body: Data([1, 2, 3]), accountId: account, signerPublicKey: signer.publicKey(), networkId: network,
            timestampMs: 123_450, nonce: "one-member-native-witness", sign: { bytes in
                calls += 1; return try signer.sign(bytes)
            })
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(Set(headers.keys), [ToriiCanonicalRequest.headerAccount, ToriiCanonicalRequest.headerWitness])
        let encoded = try XCTUnwrap(headers[ToriiCanonicalRequest.headerWitness])
        let witness = try XCTUnwrap(Data(base64Encoded: encoded))
        XCTAssertFalse(witness.isEmpty); XCTAssertLessThanOrEqual(witness.count, 4096)
        XCTAssertEqual(witness.base64EncodedString(), encoded)
        for forbidden in [ToriiCanonicalRequest.headerSignature, ToriiCanonicalRequest.headerTimestampMs, ToriiCanonicalRequest.headerNonce] {
            XCTAssertNil(headers[forbidden])
        }
    }

    func testAutomaticCredentialBranchUsesWitnessAndDirectSignerRemainsCurrentShape() throws {
        let raw = Curve25519.Signing.PrivateKey().rawRepresentation
        let signer = try SigningKey.ed25519(privateKey: raw), account = try wallet(signer)
        let walletHeaders = try ToriiCanonicalRequest.buildHeaders(method: "GET", url: url, accountId: account,
            privateKey: raw, networkId: network, timestampMs: 123_450, nonce: "wallet")
        XCTAssertEqual(Set(walletHeaders.keys), [ToriiCanonicalRequest.headerAccount, ToriiCanonicalRequest.headerWitness])
        let direct = try AccountAddress.fromAccount(publicKey: signer.publicKey()).toI105(networkPrefix: 753)
        let directHeaders = try ToriiCanonicalRequest.buildHeaders(method: "GET", url: url, accountId: direct,
            privateKey: raw, networkId: network, timestampMs: 123_450, nonce: "direct")
        XCTAssertEqual(Set(directHeaders.keys), [ToriiCanonicalRequest.headerAccount, ToriiCanonicalRequest.headerSignature,
            ToriiCanonicalRequest.headerTimestampMs, ToriiCanonicalRequest.headerNonce])
        let signature = try XCTUnwrap(Data(base64Encoded: XCTUnwrap(directHeaders[ToriiCanonicalRequest.headerSignature])))
        let verifier = try Curve25519.Signing.PublicKey(rawRepresentation: signer.publicKey())
        XCTAssertTrue(verifier.isValidSignature(signature, for: try ToriiCanonicalRequest.signatureMessage(
            networkId: network, method: "GET", url: url, timestampMs: 123_450, nonce: "direct")))
    }

    func testCanonicalASCIIAliasPreservesDirectSignaturePathAndStrictShape() throws {
        let raw = Curve25519.Signing.PrivateKey().rawRepresentation
        let signer = try SigningKey.ed25519(privateKey: raw)
        for alias in ["alice@bank", "alice@bank.sora"] {
            let headers = try ToriiCanonicalRequest.buildHeaders(method: "GET", url: url,
                accountId: alias, privateKey: raw, networkId: network, timestampMs: 123_450, nonce: "alias")
            XCTAssertEqual(headers[ToriiCanonicalRequest.headerAccount], alias)
            XCTAssertEqual(Set(headers.keys), [ToriiCanonicalRequest.headerAccount, ToriiCanonicalRequest.headerSignature,
                ToriiCanonicalRequest.headerTimestampMs, ToriiCanonicalRequest.headerNonce])
            XCTAssertNil(headers[ToriiCanonicalRequest.headerWitness])
            let signature = try XCTUnwrap(Data(base64Encoded: XCTUnwrap(headers[ToriiCanonicalRequest.headerSignature])))
            XCTAssertTrue(try Curve25519.Signing.PublicKey(rawRepresentation: signer.publicKey()).isValidSignature(signature,
                for: ToriiCanonicalRequest.signatureMessage(networkId: network, method: "GET", url: url,
                    timestampMs: 123_450, nonce: "alias")))
        }
        for malformed in ["Alice@bank", " alice@bank", "alice@bank ", "alice@@bank", "alice@bank..sora"] {
            XCTAssertThrowsError(try ToriiCanonicalRequest.buildHeaders(method: "GET", url: url,
                accountId: malformed, privateKey: raw, networkId: network, timestampMs: 1, nonce: "alias"))
        }
    }

    func testImmutableInputsSurviveCallbackMutationWithoutChangingNativePlan() throws {
        let signer = try key(), account = try wallet(signer)
        let originalSubject = try AccountAddress.fromI105(account).canonicalBytes()
        let originalMessage = try ToriiCanonicalRequest.canonicalNetworkRequestMessage(networkId: network,
            method: "POST", url: url, body: Data("before".utf8))
        let subject = NSMutableData(data: originalSubject), message = NSMutableData(data: originalMessage)
        var firstFrame: Data?, firstSignature: Data?
        let actual = try OneMemberCanonicalRequestWitnessV1.encode(subject: Data(referencing: subject),
            canonicalNetworkMessage: Data(referencing: message), timestampMs: 123_450, nonce: "immutable", sign: { frame in
                firstFrame = Data(frame)
                let signature = try signer.sign(frame)
                firstSignature = signature
                subject.setData(Data([0])); message.setData(Data([0]))
                return signature
            })
        let frame = try XCTUnwrap(firstFrame), signature = try XCTUnwrap(firstSignature)
        XCTAssertTrue(try Curve25519.Signing.PublicKey(rawRepresentation: signer.publicKey())
            .isValidSignature(signature, for: frame))
        var callbacks = 0
        let expected = try OneMemberCanonicalRequestWitnessV1.encode(subject: originalSubject,
            canonicalNetworkMessage: originalMessage, timestampMs: 123_450, nonce: "immutable", sign: { nextFrame in
                callbacks += 1
                XCTAssertEqual(nextFrame, frame)
                // Compare exact witness bytes using the SAME valid signature;
                // independent platform signing need not reproduce signature bytes.
                return signature
            })
        XCTAssertEqual(callbacks, 1)
        XCTAssertEqual(actual, expected)
    }

    func testWrongKeyArbitraryPolicyAndCallbackSignatureRefuse() throws {
        let owner = try key(), other = try key(), account = try wallet(owner)
        var calls = 0
        XCTAssertThrowsError(try ToriiCanonicalRequest.buildOneMemberWitnessHeaders(method: "GET", url: url,
            accountId: account, signerPublicKey: other.publicKey(), networkId: network, timestampMs: 1,
            nonce: "mismatch", sign: { calls += 1; return try other.sign($0) }))
        XCTAssertEqual(calls, 0)
        XCTAssertThrowsError(try ToriiCanonicalRequest.buildOneMemberWitnessHeaders(method: "GET", url: url,
            accountId: wallet(owner, second: other), signerPublicKey: owner.publicKey(), networkId: network, timestampMs: 1,
            nonce: "unsupported", sign: { calls += 1; return try owner.sign($0) }))
        XCTAssertEqual(calls, 0)
        XCTAssertThrowsError(try ToriiCanonicalRequest.buildOneMemberWitnessHeaders(method: "GET", url: url,
            accountId: account, signerPublicKey: owner.publicKey(), networkId: network, timestampMs: 1,
            nonce: "native-wrong-signature", sign: { try other.sign($0) }))
        for length in [0, 63, 65] {
            XCTAssertThrowsError(try ToriiCanonicalRequest.buildOneMemberWitnessHeaders(method: "GET", url: url,
                accountId: account, signerPublicKey: owner.publicKey(), networkId: network, timestampMs: 1,
                nonce: "signature-length", sign: { _ in Data(repeating: 0x11, count: length) }))
        }
    }
}
