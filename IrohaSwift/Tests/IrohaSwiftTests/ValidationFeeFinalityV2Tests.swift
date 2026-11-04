import Foundation
import XCTest
@testable import IrohaSwift

final class ValidationFeeFinalityV2Tests: XCTestCase {
    func testPageOutputHasIndependentUTF8ByteBound() throws {
        XCTAssertEqual(ValidationFeeFinalityV2.maximumPageJSONBytes, 4 * 1024 * 1024)
        // A framing check does not confer proof authority or construct a verified page.
        XCTAssertNoThrow(try ValidationFeeFinalityV2.validatePageJSONBytes(
            Data(repeating: 0x20, count: ValidationFeeFinalityV2.maximumPageJSONBytes)))
        XCTAssertNoThrow(try ValidationFeeFinalityV2.validatePageJSONBytes(
            Data(#"{"projection":null}"#.utf8)))
        for bytes in [Data(), Data([0xc3, 0x28]), Data([0xed, 0xa0, 0x80]),
                      Data(repeating: 0x20, count: ValidationFeeFinalityV2.maximumPageJSONBytes + 1)] {
            XCTAssertThrowsError(try ValidationFeeFinalityV2.validatePageJSONBytes(bytes)) {
                XCTAssertEqual($0 as? ValidationFeeFinalityErrorV2, .invalidNativeOutput)
            }
        }
    }

    func testRejectsInvalidBoundsBeforeNativeAdmission() throws {
        let hash = Data(repeating: 1, count: 32)
        for checkpoint in [Data(), Data(count: ValidationFeeFinalityV2.maximumCheckpointBytes + 1)] {
            XCTAssertThrowsError(try ValidationFeeFinalityV2.request(checkpoint: checkpoint)) {
                XCTAssertEqual($0 as? ValidationFeeFinalityErrorV2, .invalidInput)
            }
        }
        for proof in [Data(), Data(count: ValidationFeeFinalityV2.maximumProofBytes + 1)] {
            XCTAssertThrowsError(try ValidationFeeFinalityV2.verify(proof: proof, networkID: hash,
                policyChainGenesisHash: hash, checkpoint: Data([1]))) {
                XCTAssertEqual($0 as? ValidationFeeFinalityErrorV2, .invalidInput)
            }
        }
        XCTAssertThrowsError(try ValidationFeeFinalityV2.verify(proof: Data([1]), networkID: Data(),
            policyChainGenesisHash: hash, checkpoint: Data([1]))) {
            XCTAssertEqual($0 as? ValidationFeeFinalityErrorV2, .invalidInput)
        }
    }

    func testGenuineNativeDecoderRefusesMalformedCheckpointAndProof() throws {
        XCTAssertTrue(NoritoNativeBridge.shared.isAvailable)
        XCTAssertThrowsError(try ValidationFeeFinalityV2.request(checkpoint: Data([1]))) {
            guard case .nativeRejected = $0 as? ValidationFeeFinalityErrorV2 else {
                return XCTFail("Malformed checkpoint must reach and be refused by native verification: \($0)")
            }
        }
        XCTAssertThrowsError(try ValidationFeeFinalityV2.verify(proof: Data([1]),
            networkID: Data(repeating: 1, count: 32), policyChainGenesisHash: Data(repeating: 1, count: 32),
            checkpoint: Data([1]))) {
            guard case .nativeRejected = $0 as? ValidationFeeFinalityErrorV2 else {
                return XCTFail("Malformed proof must reach and be refused by native verification: \($0)")
            }
        }
    }
}
