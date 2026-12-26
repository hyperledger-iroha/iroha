import CryptoKit
import Foundation
import XCTest
@testable import IrohaSwift

final class NativeFiCheckpointAdvanceV1Tests: XCTestCase {
    func testMalformedAndOverBoundPagesRefuseBeforeNativeDispatch() throws {
        let checkpoint = Data([1]), sha = Data(repeating: 2, count: 32), context = Data(repeating: 3, count: 32)
        for page in [[], [Data([1])], [Data(), Data([1])],
                     Array(repeating: Data([1]), count: 4097),
                     [Data(repeating: 1, count: 16 * 1024 * 1024), Data([1])]] {
            XCTAssertThrowsError(try NativeFiCheckpointAdvanceV1.validate(checkpoint: checkpoint,
                proofOriginals: page, chain: "chain", sha: sha, height: 2, context: context))
        }
        for height in [UInt64(0), UInt64.max] {
            XCTAssertThrowsError(try NativeFiCheckpointAdvanceV1.validate(checkpoint: checkpoint,
                proofOriginals: [Data([1]), Data([2])], chain: "chain", sha: sha, height: height, context: context))
        }
        try NativeFiCheckpointAdvanceV1.validate(checkpoint: checkpoint,
            proofOriginals: [Data([1]), Data([2])], chain: "chain", sha: sha, height: 2, context: context)
    }

    func testNativeMetadataChecksDigestDomainSuccessorAndFullUnsignedHeight() throws {
        let checkpoint = Data([4, 5, 6]), height = UInt64.max - 1
        let object: [String: String] = ["schema": "iroha.fi-checkpoint-advance.verified.v1",
            "networkId": "network", "chainId": "chain", "anchorHeight": String(height - 1),
            "height": String(height), "proofCount": "2",
            "checkpointSha256": SHA256.hash(data: checkpoint).map { String(format: "%02x", $0) }.joined(),
            "contextId": String(repeating: "03", count: 32), "blockHash": String(repeating: "05", count: 32)]
        func decode(_ value: [String: String], _ cp: Data = checkpoint) throws -> VerifiedFiCheckpointAdvanceV1 {
            try NativeFiCheckpointAdvanceV1.decodeNativeResult(JSONSerialization.data(withJSONObject: value),
                checkpoint: cp, network: "network", chain: "chain", anchorHeight: height - 1, proofCount: 2)
        }
        let verified = try decode(object)
        XCTAssertEqual(verified.height, height); XCTAssertEqual(verified.checkpoint, checkpoint)
        XCTAssertThrowsError(try decode(object, Data([4, 5, 7])))
        for (key, value) in [("networkId", "other"), ("chainId", "other"), ("anchorHeight", "2"),
                             ("height", String(height - 1)), ("height", "0" + String(height)),
                             ("height", String(UInt64.max)), ("proofCount", "3"),
                             ("contextId", String(repeating: "00", count: 32)),
                             ("blockHash", String(repeating: "04", count: 32)), ("extra", "field")] {
            var changed = object; changed[key] = value
            XCTAssertThrowsError(try decode(changed), key)
        }
    }

    // The Rust native_checkpoint_advance_fixtures exporter certifies heights 2 through 4.
    func testCertifiedPageAdvancesThroughNativeBridgeAndRefusesSubstitutions() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../fixtures/sumeragi/native-finality").standardizedFileURL
        func load(_ name: String, _ sha256: String) throws -> Data {
            let bytes = try Data(contentsOf: root.appendingPathComponent(name))
            XCTAssertEqual(Data(SHA256.hash(data: bytes)), try XCTUnwrap(Data(hexString: sha256)), name)
            return bytes
        }
        let original = try load("height-2-checkpoint.nrt",
            "77c8bfa2db99641d22fbb3ffcb0d4753addbd96f51c62257e1f1a42da0594983")
        let promoted = try load("advance/height-4-checkpoint.nrt",
            "b9731c766fbdd4324e5ba09d492d14ed2a03713703ca287406d8437bdd6016bd")
        let proofs = [
            try load("advance/proof-2.nrt",
                "b5b18d624c91b247028f3bf4b72af5abe6e923ffd925ffe502bfe6028b349b99"),
            try load("advance/proof-3.nrt",
                "0efd736c03ac067fb4f49045e6b9b633bdd010df2922f4d9a62a40ee034fe6ad"),
            try load("advance/proof-4.nrt",
                "1c32dab430d64f922f5bf78903cb653202188d4ab74b5736b3bd0c88579a9d01"),
        ]
        let trustedNetwork = try NetworkId(literal: "hash:B8133AA4563578943322CA6D368C5D8E088A9957DBE02FDEC5187E04983915F1#115A")
        let trustedChain = "portable-native-fixture"
        let anchorContext = try XCTUnwrap(Data(hexString: "cbd9e24ba5738317d6ee06c15c1445e696c8e5d9092724d484c35bd03fc80099"))
        let digest = Data(SHA256.hash(data: original))
        func advance(_ frames: [Data], checkpoint: Data = original, network: NetworkId = trustedNetwork,
                     chain: String = trustedChain, sha: Data = digest, height: UInt64 = 2,
                     context: Data = anchorContext) throws -> VerifiedFiCheckpointAdvanceV1 {
            try NativeFiCheckpointAdvanceV1.advance(checkpoint: checkpoint, proofOriginals: frames,
                networkId: network, expectedChain: chain, expectedSHA256: sha, expectedHeight: height,
                expectedContextID: context)
        }

        let result = try advance(proofs)
        XCTAssertEqual(result.checkpoint, promoted)
        XCTAssertEqual(result.checkpointSHA256, Data(SHA256.hash(data: promoted)))
        XCTAssertEqual(result.anchorHeight, 2)
        XCTAssertEqual(result.height, 4)
        XCTAssertEqual(result.proofCount, proofs.count)
        XCTAssertEqual(result.contextID, try XCTUnwrap(Data(hexString: "22e8fb183a38eed24e20d5aa29e9d8ae6fd93da5b9894aac7e95c951fa154a9d")))
        XCTAssertEqual(result.blockHash, try XCTUnwrap(Data(hexString: "3435725c6468a50eef964ce6a88a9c452a33cbe9bb7c685db145d8475a925669")))

        var mutated = proofs
        mutated[mutated.count - 1][0] ^= 1
        XCTAssertThrowsError(try advance(mutated))
        var truncated = proofs
        truncated[truncated.count - 1].removeLast()
        XCTAssertThrowsError(try advance(truncated))
        XCTAssertThrowsError(try advance(Array(proofs.dropFirst())))
        XCTAssertThrowsError(try advance([proofs[0], proofs[2]]))
        let foreignNetwork = try NetworkId(bytes: Data(repeating: 0x11, count: 32))
        XCTAssertNotEqual(foreignNetwork, trustedNetwork)
        XCTAssertThrowsError(try advance(proofs, network: foreignNetwork))
        XCTAssertThrowsError(try advance(proofs, chain: trustedChain + "-foreign"))
        var wrongDigest = digest
        wrongDigest[0] ^= 1
        XCTAssertThrowsError(try advance(proofs, sha: wrongDigest))
        XCTAssertThrowsError(try advance(proofs, height: 3))
        var wrongContext = anchorContext
        wrongContext[0] ^= 1
        XCTAssertThrowsError(try advance(proofs, context: wrongContext))
        XCTAssertThrowsError(try advance([]))
        XCTAssertThrowsError(try advance([proofs[0]]))
        XCTAssertThrowsError(try advance(proofs, checkpoint: Data()))
        XCTAssertThrowsError(try advance(proofs, height: 0))
        XCTAssertThrowsError(try advance(proofs, sha: digest.dropLast()))
        XCTAssertThrowsError(try advance(proofs, context: anchorContext.dropLast()))
    }
}
