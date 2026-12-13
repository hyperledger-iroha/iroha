import XCTest
@testable import IrohaSwift

final class AccountReadPermissionMultisigV1Tests: XCTestCase {
    private let networkLiteral =
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
    private let source = "soraｶpｺCMzh9tﾈ9FﾕsAMBCﾖDv87ﾗｹﾐHPﾌﾜヱｦｺﾚﾂZﾍnHﾔDｸﾑrヱZヰYFya9ﾀｹL8cｲﾜPHWTKQ"
    private let reporter = "soraQｺUﾋﾘｲｽywKNzFnXFｽzｾ14YuVHxGヱｹﾎﾀﾄﾏﾕeﾑqMudm5AヱﾈpjvﾀﾖiｽMﾌﾏGcｶﾏLB3F64"

    func testDraftBindsExactApprovedFeeJSONAndRejectsAlteration() throws {
        let fee = FeePaymentIntent.authority(chargeLimits: [
            try FeeChargeLimit(kind: .nexus,
                               assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                               maxAmount: "1")
        ], gasLimit: 100)
        let feeJSON = try fee.canonicalJSONData()
        let network = try NetworkId(literal: networkLiteral)
        let policy = try sourcePolicy()
        let draft = try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON
        )
        XCTAssertEqual(draft.authorityPolicy, policy)
        #if canImport(Darwin)
        XCTAssertEqual(
            try draft.payloadHash().hexEncodedString(),
            "4e7a80de1546dd739b1d758d72708c9c66d69c4a385891825ab7e69716ab4ed9"
        )
        let trailing = try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy + Data([0]), reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON
        )
        XCTAssertThrowsError(try trailing.payloadHash()) { error in
            XCTAssertEqual(error as? AccountReadPermissionSigningErrorV1, .nativeRejected(-4))
        }
        #endif
        var changed = String(decoding: feeJSON, as: UTF8.self)
        changed = changed.replacingOccurrences(of: #""gas_limit":100"#, with: #""gas_limit":101"#)
        XCTAssertThrowsError(try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: Data(changed.utf8)
        ))
        XCTAssertThrowsError(try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON + Data([0x0a])
        ))
        let emptyFee = FeePaymentIntent.authority(chargeLimits: [], gasLimit: nil)
        XCTAssertThrowsError(try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
            change: .grant, creationTimeMs: 1,
            feePayment: emptyFee, feePaymentJSON: emptyFee.canonicalJSONData()
        ))
    }

    func testAuthorityPolicyIsBoundedBeforeAnyNativeCall() throws {
        let fee = FeePaymentIntent.authority(chargeLimits: [
            try FeeChargeLimit(kind: .nexus,
                               assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                               maxAmount: "1")
        ], gasLimit: 100)
        let feeJSON = try fee.canonicalJSONData()
        let network = try NetworkId(literal: networkLiteral)
        XCTAssertEqual(AccountReadPermissionMultisigV1.maximumAuthorityPolicyBytes, 4_096)
        for policy in [Data(), Data(repeating: 0, count: 4_097)] {
            XCTAssertThrowsError(try AccountReadPermissionMultisigV1(
                networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
                change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON
            )) { error in
                XCTAssertEqual(error as? AccountReadPermissionSigningErrorV1, .invalidAuthorityPolicy)
            }
        }
        let draft = try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: try sourcePolicy(), reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON
        )
        XCTAssertEqual(draft.authorityPolicy, try sourcePolicy())
    }

    /// `norito::encode_canonical` of the 1-of-1 policy whose member is
    /// `KeyPair::from_seed(vec![72; 32], Algorithm::Ed25519)` with weight 1.
    private func sourcePolicy() throws -> Data {
        try XCTUnwrap(Data(hexString:
            "4e52543000006e8fbc3943cab694084bd8d398e3d769005d0000000000000037eb98eefca710f202" +
            "01010201005701000000000000004e4a2100000000000000010001d401ee01c10186019f01b101b8" +
            "01a401e801170151016a01d501a901310155017c01b50168010501c301eb011601e801f301a80103" +
            "01d6014701df01780169020100"
        ))
    }
}
