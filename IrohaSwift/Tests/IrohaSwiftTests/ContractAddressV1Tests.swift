import XCTest
@testable import IrohaSwift

final class ContractAddressV1Tests: XCTestCase {
    /// The subject is the protocol account `iroha:contract-subject:v1` over the literal's UTF-8
    /// bytes (`specs/account_id_commitment.md` section 6.10).
    func testSubjectIsTheContractSubjectProtocolAccount() throws {
        let literal = "irohac1qyqqqqqqqqqqqqz6putm9wv6wkf4r22v02ktg4af7n3n7egd607g2"
        let subject = AccountIdBytes.protocolAccount(
            domain: Data("iroha:contract-subject:v1".utf8),
            fields: [Data(literal.utf8)]
        )
        XCTAssertEqual(
            subject.canonicalHex,
            "0x140008d776a86af6ed7068b0da5be3eff3967d85d1bffaebde2bfd54e4931bd9add0c01e1d2a0b33c8b1bd9718e53da73ee7"
        )
        XCTAssertEqual(try ContractAddressV1.subjectAccountId(literal), subject.toI105(chainDiscriminant: 753))
        XCTAssertEqual(
            try ContractAddressV1.subjectAccountId(literal),
            "sora2F8ﾁzFﾌﾜwｹ4dGﾇYﾒUyヰTﾙｿヱJyﾚｷXw7yfKrrﾓdﾒﾑﾂZｴﾚｦn7mﾚjﾃ3ﾛｴ9W9ﾛtyRKWJTXC"
        )
    }

    /// `ContractAddress::subject_id` for `KNOWN_ADDRESS` in
    /// `crates/iroha_data_model/tests/contract_subject_derivation.rs`, rendered on chain 753.
    func testSubjectMatchesRustContractAddressVector() throws {
        let literal = "irohac1qyqqqqqqqqqqqqpze5aq5vfxha4qlvu4q80e0ff4yesw50c37z96q"
        XCTAssertEqual(
            try ContractAddressV1.subjectAccountId(literal),
            "sora2FAﾗﾚﾛsﾌﾔ2fScjｻｼxﾗUuXu1yGｶfﾉﾁｱﾇM5YﾓﾇpzSf8ﾖcDfNｵﾇｾﾂﾃ8ｵﾕ4ﾄRﾗﾄｴ6LXSSV"
        )
    }

    func testSubjectDerivationRejectsNoncanonicalAddress() {
        XCTAssertThrowsError(try ContractAddressV1.subjectAccountId("not-a-contract")) { error in
            XCTAssertEqual(error as? ContractAddressV1Error, .invalidLiteral)
        }
        XCTAssertFalse(
            ContractAddressV1.isCanonical(
                "sorac1qyqqqqqqqqqqqqz6putm9wv6wkf4r22v02ktg4af7n3n7egq20h5l"
            )
        )
    }

    func testCompactCanonicalPrimitivesRejectNoncanonicalDecimalSpellings() throws {
        XCTAssertEqual(
            try CanonicalNorito.encodeCompactDecimal("0.25"),
            Data([5, 1, 0, 0, 0, 25, 4, 2, 0, 0, 0])
        )
        for value in ["+1", "01", "-0", "1.0", "0.250"] {
            XCTAssertThrowsError(try CanonicalNorito.encodeCompactDecimal(value))
        }
        XCTAssertThrowsError(try CanonicalNorito.encodeCompactQuantity("-1"))
    }
}
