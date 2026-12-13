import XCTest
@testable import IrohaSwift

final class MultisigSpecBuilderTests: XCTestCase {
    private let a = "ed01203D4017C3E843895A92B70AA74D1B7EBC9C982CCF2EC4968CC0CD55F12AF4660C"
    private let b = "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A"

    private func makePayload(ttl: UInt64) throws -> MultisigSpecPayload {
        try MultisigSpecBuilder().setThreshold(300).setTransactionTtl(milliseconds: ttl)
            .addMember(publicKey: b, weight: 1).addMember(publicKey: a, weight: 299).build()
    }

    func testPolicyRoundTripAndCanonicalOrder() throws {
        let payload = try makePayload(ttl: 60_000)
        let json = try payload.encodeJSON()
        let expected = #"{"policy":{"members":[{"public_key":"\#(a)","weight":299},{"public_key":"\#(b)","weight":1}],"threshold":300,"version":1},"transaction_ttl_ms":60000}"#
        XCTAssertEqual(String(decoding: json, as: UTF8.self), expected)
        XCTAssertEqual(try JSONDecoder().decode(MultisigSpecPayload.self, from: json), payload)
        let other = try makePayload(ttl: 1)
        XCTAssertEqual(try payload.accountAddress().canonicalBytes(), try other.accountAddress().canonicalBytes())
        for bad in [
            #"{"signatories":{},"quorum":1,"transaction_ttl_ms":1}"#,
            expected.replacingOccurrences(of: a, with: b),
            expected.replacingOccurrences(of: a, with: "#").replacingOccurrences(of: b, with: a)
                .replacingOccurrences(of: "#", with: b),
            expected.replacingOccurrences(of: "60000", with: "0"),
            expected.replacingOccurrences(of: #""version":1"#, with: #""version":2"#),
            expected.replacingOccurrences(of: #""policy":"#, with: #""quorum":300,"policy":"#)
        ] {
            XCTAssertThrowsError(try JSONDecoder().decode(MultisigSpecPayload.self, from: Data(bad.utf8)))
        }
    }

    func testInvalidBuilderAndRemoval() throws {
        let builder = MultisigSpecBuilder()
        XCTAssertThrowsError(try builder.build())
        XCTAssertThrowsError(try builder.setThreshold(1).build())
        XCTAssertThrowsError(try builder.setTransactionTtl(milliseconds: 1).build())
        XCTAssertThrowsError(try builder.addMember(publicKey: a, weight: 0).build())
        builder.removeMember(publicKey: a).addMember(publicKey: a, weight: 1)
        XCTAssertThrowsError(try builder.addMember(publicKey: a, weight: 2).build())
        builder.removeMember(publicKey: a).addMember(publicKey: b, weight: 1)
        XCTAssertEqual(try builder.build().policy.members.map(\.publicKey), [b])
        XCTAssertThrowsError(try builder.setThreshold(2).build())
        XCTAssertThrowsError(try builder.setThreshold(0).build())
        XCTAssertThrowsError(try builder.setThreshold(1).addMember(publicKey: a.lowercased(), weight: 1).build())
        XCTAssertThrowsError(try makePayload(ttl: 0)) { error in
            XCTAssertEqual(error as? MultisigSpecBuilderError, .transactionTtlZero)
        }
    }

    func testOversizedPolicyFailsBeforeDerivingAnAccount() throws {
        let builder = MultisigSpecBuilder().setThreshold(1).setTransactionTtl(milliseconds: 1)
        for i in 1...51 {
            let key = CanonicalNorito.publicKeyMultihash(
                algorithm: .mlDsa87, payload: Data(repeating: UInt8(i), count: 2592)
            )
            builder.addMember(publicKey: key, weight: 1)
        }
        XCTAssertThrowsError(try builder.build()) { error in
            XCTAssertEqual(error as? MultisigSpecBuilderError, .policyTooLarge)
        }
    }

    func testRejectMismatchedRegistrationAndResolvedAccount() throws {
        let keypair = try Keypair(privateKeyBytes: Data(repeating: 0x35, count: 32))
        let single = try keypair.accountId()
        let payload = try makePayload(ttl: 1)
        let request = MultisigRegisterRequest(
            networkId: TestNetworkIds.canonical, authority: single, accountId: single,
            spec: payload, feePayment: .authority(chargeLimits: [], gasLimit: nil)
        )
        XCTAssertThrowsError(try SwiftTransactionEncoder.encodeMultisigRegister(
            request: request, keypair: keypair, creationTimeMs: 1
        )) { error in
            XCTAssertEqual(error as? MultisigSpecBuilderError, .accountMismatch)
        }
        let json = String(decoding: try payload.encodeJSON(), as: UTF8.self)
        let body = #"{"resolved_multisig_account_id":"\#(single)","spec":\#(json)}"#
        XCTAssertThrowsError(try JSONDecoder().decode(ToriiMultisigSpecResponse.self, from: Data(body.utf8))) { error in
            XCTAssertEqual(error as? MultisigSpecBuilderError, .accountMismatch)
        }
    }

    func testProposalTtlPreviewClampsToPolicyCap() throws {
        let payload = try makePayload(ttl: 60_000)
        let preview = payload.previewProposalExpiry(
            requestedTtlMs: 120_000,
            now: Date(timeIntervalSince1970: 0)
        )

        XCTAssertTrue(preview.wasCapped)
        XCTAssertEqual(preview.policyCapMs, 60_000)
        XCTAssertEqual(preview.effectiveTtlMs, 60_000)
        XCTAssertEqual(preview.expiresAtMs, 60_000)
    }

    func testProposalTtlPreviewKeepsShorterOverride() throws {
        let payload = try makePayload(ttl: 60_000)
        let preview = payload.previewProposalExpiry(
            requestedTtlMs: 30_000,
            now: Date(timeIntervalSince1970: 0)
        )

        XCTAssertFalse(preview.wasCapped)
        XCTAssertEqual(preview.policyCapMs, 60_000)
        XCTAssertEqual(preview.effectiveTtlMs, 30_000)
        XCTAssertEqual(preview.expiresAtMs, 30_000)
    }

    func testProposalTtlPreviewSaturatesOutOfRangeClock() throws {
        let payload = try makePayload(ttl: 1)

        let preview = payload.previewProposalExpiry(
            requestedTtlMs: nil,
            now: Date(timeIntervalSince1970: Double(UInt64.max))
        )

        XCTAssertEqual(preview.expiresAtMs, UInt64.max)
    }

    func testProposalTtlEnforcementRejectsAboveCap() throws {
        let payload = try makePayload(ttl: 60_000)
        XCTAssertThrowsError(try payload.enforceProposalExpiry(requestedTtlMs: 120_000)) { error in
            XCTAssertEqual(error as? MultisigProposalTtlError,
                           .overrideExceedsPolicy(requested: 120_000, cap: 60_000))
        }
    }

    func testProposalTtlEnforcementAcceptsShorterOverride() throws {
        let payload = try makePayload(ttl: 60_000)
        let preview = try payload.enforceProposalExpiry(requestedTtlMs: 10_000,
                                                        now: Date(timeIntervalSince1970: 0))
        XCTAssertFalse(preview.wasCapped)
        XCTAssertEqual(preview.effectiveTtlMs, 10_000)
        XCTAssertEqual(preview.expiresAtMs, 10_000)
    }
}
