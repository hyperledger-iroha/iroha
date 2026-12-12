import XCTest
@testable import IrohaSwift

final class AccountReadPermissionMultisigV1Tests: XCTestCase {
    private let networkLiteral =
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
    private let source = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"
    private let reporter = "testQﾌTﾕﾈﾋpM2bﾗLY7ﾅﾓ6ｱBｼcヱGﾃ9Aﾌrﾛw6bﾑﾘﾘQｼﾕﾊqｦ4ﾄｼﾄHｽAVXﾖYDoﾐScgﾃT7WF6F"

    func testDraftBindsExactApprovedFeeJSONAndRejectsAlteration() throws {
        let fee = FeePaymentIntent.authority(chargeLimits: [
            try FeeChargeLimit(kind: .nexus,
                               assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                               maxAmount: "1")
        ], gasLimit: 100)
        let feeJSON = try fee.canonicalJSONData()
        let network = try NetworkId(literal: networkLiteral)
        let policy = try sourcePolicy()
        XCTAssertNoThrow(try AccountReadPermissionMultisigV1(
            networkId: network, authority: source, authorityPolicy: policy, reportingAccount: reporter,
            change: .grant, creationTimeMs: 1, feePayment: fee, feePaymentJSON: feeJSON
        ))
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

    /// The source account's own `MultisigPolicy` frame, read from its `AccountController`.
    private func sourcePolicy() throws -> Data {
        var controller = CanonicalNoritoReader(
            data: AccountIdCodec.encode(try AccountAddress.fromI105(source))
        )
        XCTAssertEqual(try controller.readEnumTag(layout: .compact), 1)
        let policy = try controller.readField(layout: .compact)
        try controller.requireFinished()
        return policy
    }
}
