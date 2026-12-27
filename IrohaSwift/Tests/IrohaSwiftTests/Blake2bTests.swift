import XCTest
@testable import IrohaSwift

final class Blake2bTests: XCTestCase {
    func testVectorABC() {
        let digest = Blake2b.hash256(Data("abc".utf8))
        let hex = digest.map { String(format: "%02x", $0) }.joined()
        // Known blake2b-256("abc")
        XCTAssertEqual(hex, "bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319")
    }

    func testPersonalizedHash384MatchesTheAccountCommitmentCheckValue() {
        // specs/account_id_commitment.md section 10: BLAKE2b("abc", person = "iroha:acct:id:v1").
        let person = Data("iroha:acct:id:v1".utf8)
        let digest = Blake2b.hash384(Data("abc".utf8), personal: person)
        XCTAssertEqual(
            digest.map { String(format: "%02x", $0) }.joined(),
            "94288dad9e877de98eb3311679e8c0bdb01ad58327c85972194263470731b4f997b5b20818ab26a410564a1fbfc189c4"
        )
        XCTAssertNotEqual(Blake2b.hash512(Data("abc".utf8), personal: person).prefix(48), digest)
    }
}
