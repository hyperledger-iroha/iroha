import CryptoKit
import XCTest
@testable import IrohaSwift

/// `AccountIdCodec`, the owner of the account-id wire form. The compact digests are the ones the
/// Kotlin and C# owners pin for the same accounts, captured before any SDK moved its encoder, so
/// they show the three SDKs write the same account-id bytes and that the move changed none.
final class AccountIdCodecTests: XCTestCase {
    private let compactDigests: [String: String] = [
        "addr-single-default-ed25519": "82dfcc376ad8ac1a7425be7f367509b0f1e75553aa97a4a345d0687597256d43",
        "addr-single-treasury-ed25519": "834ed327c64b451341229b7438d5c8788355ad484ee220695e11b0949538a34c",
        "addr-multisig-council-threshold3": "50fd03fcce15910ccf6d75b0f2ad75be58d34a49cb84f4042726e3d374758ec2",
        "addr-multisig-wonderland-threshold2": "55e33883c283c5eb59ffcf814b9272c3afd9148467277f20d5bbbab192ad870b",
        "addr-multisig-default-quorum3": "96ba1bc2c6557efbd9db816028c663071ef5ab464c304be04912fbcfb15ee851",
    ]

    func testCompactAccountIdBytesAreThePinnedBytes() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "AccountIdCodec decodes through the native account-address validator"
        )
        let accounts = try positiveAddressVectors()
        XCTAssertEqual(Set(accounts.keys), Set(compactDigests.keys))
        for (caseId, address) in accounts {
            let encoded = try AccountIdCodec.encode(address)
            let digest = SHA256.hash(data: encoded).map { String(format: "%02x", $0) }.joined()
            XCTAssertEqual(digest, compactDigests[caseId], caseId)
            XCTAssertEqual(encoded, try address.compactNoritoAccountControllerPayload(), caseId)

            let decoded = try AccountIdCodec.decode(encoded)
            XCTAssertEqual(try decoded.canonicalBytes(), try address.canonicalBytes(), caseId)
            XCTAssertTrue(AccountIdCodec.isCanonical(encoded), caseId)
            XCTAssertFalse(AccountIdCodec.isCanonical(encoded + Data([0])), caseId)
            XCTAssertThrowsError(try AccountIdCodec.decode(encoded + Data([0])), caseId)
            XCTAssertEqual(
                AccountIdCodec.singleKey(of: address)?.publicKey,
                address.singleControllerInfo()?.publicKey,
                caseId
            )
            XCTAssertEqual(AccountIdCodec.singleKey(of: address) == nil, caseId.hasPrefix("addr-multisig"), caseId)
        }
    }

    func testFixedLayoutAccountIdIsTheCanonicalNoritoAccountId() throws {
        try requireNativeTestCapability(
            NoritoNativeBridge.shared.isAccountAddressCodecAvailable,
            "AccountIdCodec decodes through the native account-address validator"
        )
        for (caseId, address) in try positiveAddressVectors() {
            let literal = try address.toI105(networkPrefix: 753)
            XCTAssertEqual(
                try CanonicalNorito.encodeAccountId(literal),
                try AccountIdCodec.encode(address, layout: .fixed),
                caseId
            )
            XCTAssertEqual(
                try CanonicalNorito.encodeCompactAccountId(literal),
                try AccountIdCodec.encode(address),
                caseId
            )
            XCTAssertEqual(
                try AccountIdCodec.decode(try AccountIdCodec.encode(address, layout: .fixed), layout: .fixed)
                    .canonicalBytes(),
                try address.canonicalBytes(),
                caseId
            )
        }
    }

    private func positiveAddressVectors() throws -> [String: AccountAddress] {
        let fixtureURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("fixtures/account/address_vectors.json")
        let root = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: fixtureURL)) as? [String: Any]
        )
        let cases = try XCTUnwrap(root["cases"] as? [String: Any])
        let positives = try XCTUnwrap(cases["positive"] as? [[String: Any]])
        var accounts: [String: AccountAddress] = [:]
        for entry in positives {
            let caseId = try XCTUnwrap(entry["case_id"] as? String)
            let encodings = try XCTUnwrap(entry["encodings"] as? [String: Any])
            let hex = try XCTUnwrap(encodings["canonical_hex"] as? String)
            let bytes = try XCTUnwrap(Data(hexString: String(hex.dropFirst(2))))
            accounts[caseId] = try AccountAddress.fromCanonicalBytes(bytes)
        }
        return accounts
    }
}
