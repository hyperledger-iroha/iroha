import Foundation
import XCTest
@testable import IrohaSwift

/// Rust/Swift golden coverage for every first-release P-256 key/signature wire
/// occurrence and every domain-separated message signed by the device key.
final class KagemushaDeviceAuthorityWireParityTests: XCTestCase {
    func testEveryDeviceAuthorityWireOccurrenceMatchesRust() throws {
        let rust = try rustFixture()
        XCTAssertEqual(rust.count, 16)

        let keyBytes = try hex(rust[0])
        let keyReference = try hex(rust[1])
        let key = try KagemushaDevicePublicKeyV2(sec1Bytes: keyBytes)
        let amount = try KagemushaScaledAmount(atomicUnits: "50000000", scale: 9)
        let note = try KagemushaSpendableNoteDescriptor(
            chainID: rust[13],
            assetDefinitionID: rust[14],
            noteCommitment: fixed32(0x31),
            spendNullifier: fixed32(0x32),
            amount: amount
        )
        let requestPayload = try KagemushaRecipientPaymentRequestSigningPayload(
            chainID: rust[13],
            assetDefinitionID: rust[14],
            amount: amount,
            recipient: rust[15],
            recipientKeyReference: keyReference,
            receiverDeviceID: Self.deviceID,
            receiverPublicKey: key,
            requestID: fixed32(0x33),
            issuedAtMilliseconds: 1_700_000_000_000,
            expiresAtMilliseconds: 1_700_000_300_000,
            recipientOutput: note,
            senderOutputProverMaterial: Data([0x36, 0x37, 0x38])
        )
        let requestPayloadArchive = try hex(rust[2])
        XCTAssertEqual(
            try KagemushaRecursiveSpendCodecs.encodeRecipientRequestPayload(requestPayload),
            requestPayloadArchive
        )
        XCTAssertEqual(occurrences(of: keyBytes, in: requestPayloadArchive), 1)

        let requestSigningBytes = try hex(rust[3])
        let requestSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[4]))
        let swiftRequestSigningBytes = try requestPayload.signingBytes()
        XCTAssertEqual(swiftRequestSigningBytes, requestSigningBytes)
        XCTAssertEqual(occurrences(of: keyBytes, in: requestSigningBytes), 1)
        XCTAssertTrue(key.isValidSignature(requestSignature, for: requestSigningBytes))
        let request = try requestPayload.signed(signature: requestSignature)
        XCTAssertEqual(request.archive, try hex(rust[5]))
        XCTAssertEqual(occurrences(of: keyBytes, in: request.archive), 1)
        XCTAssertEqual(occurrences(of: requestSignature.rawBytes, in: request.archive), 1)
        XCTAssertEqual(try KagemushaRecursiveSpendCodecs.decodeRecipientRequest(request.archive), request)

        let authorizationFields = try KagemushaRequestAuthorizationFields(
            authorityAccountId: rust[15],
            deviceId: Self.deviceID,
            registrationId: fixed32(0x41),
            devicePublicKey: key,
            operationId: fixed32(0x42),
            issuedAtMs: 1_700_000_000_000,
            expiresAtMs: 1_700_000_060_000,
            nonce: fixed32(0x43),
            payloadDigest: fixed32(0x44)
        )
        let authorizationSigningBytes = try hex(rust[6])
        let authorizationSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[7]))
        XCTAssertEqual(try authorizationFields.signingBytes(), authorizationSigningBytes)
        XCTAssertEqual(occurrences(of: keyBytes, in: authorizationSigningBytes), 1)
        XCTAssertTrue(key.isValidSignature(authorizationSignature, for: authorizationSigningBytes))
        let authorization = try authorizationFields.signed(signature: authorizationSignature)
        XCTAssertEqual(authorization.archive, try hex(rust[8]))
        XCTAssertEqual(occurrences(of: keyBytes, in: authorization.archive), 1)
        XCTAssertEqual(
            occurrences(of: authorizationSignature.rawBytes, in: authorization.archive),
            1
        )

        let acknowledgementPayloadArchive = try hex(rust[9])
        let acknowledgementPayload = try KagemushaRecursiveSpendCodecs
            .decodeAcknowledgementPayload(acknowledgementPayloadArchive)
        XCTAssertEqual(acknowledgementPayload.receiverPublicKey, key)
        XCTAssertEqual(acknowledgementPayload.receiverKeyReference, keyReference)
        XCTAssertEqual(occurrences(of: keyBytes, in: acknowledgementPayloadArchive), 1)
        XCTAssertEqual(
            KagemushaRecursiveSpendCodecs.encodeAcknowledgementPayload(
                operationID: acknowledgementPayload.operationID,
                recipientRequestDigest: acknowledgementPayload.recipientRequestDigest,
                paymentBundleDigest: acknowledgementPayload.paymentBundleDigest,
                recipientCommitment: acknowledgementPayload.recipientCommitment,
                acceptedAtMilliseconds: acknowledgementPayload.acceptedAtMilliseconds,
                receiverDeviceID: acknowledgementPayload.receiverDeviceID,
                receiverKeyReference: acknowledgementPayload.receiverKeyReference,
                receiverPublicKey: acknowledgementPayload.receiverPublicKey
            ),
            acknowledgementPayloadArchive
        )

        let acknowledgementSigningBytes = try hex(rust[10])
        let acknowledgementSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[11]))
        XCTAssertEqual(try acknowledgementPayload.signingBytes(), acknowledgementSigningBytes)
        XCTAssertEqual(occurrences(of: keyBytes, in: acknowledgementSigningBytes), 1)
        XCTAssertTrue(key.isValidSignature(acknowledgementSignature, for: acknowledgementSigningBytes))
        let acknowledgementArchive = try hex(rust[12])
        XCTAssertEqual(
            try KagemushaRecursiveSpendCodecs.encodeAcknowledgement(
                payload: acknowledgementPayload,
                signature: acknowledgementSignature
            ),
            acknowledgementArchive
        )
        XCTAssertEqual(occurrences(of: keyBytes, in: acknowledgementArchive), 1)
        XCTAssertEqual(
            occurrences(of: acknowledgementSignature.rawBytes, in: acknowledgementArchive),
            1
        )
        let acknowledgement = try KagemushaRecursiveSpendCodecs
            .decodeAcknowledgement(acknowledgementArchive)
        XCTAssertEqual(acknowledgement.payload, acknowledgementPayload)
        XCTAssertEqual(acknowledgement.signature, acknowledgementSignature)
    }

    func testSubstitutedKeysMessagesAndSignaturesFailClosed() throws {
        let rust = try rustFixture()
        let key = try KagemushaDevicePublicKeyV2(sec1Bytes: hex(rust[0]))
        let requestMessage = try hex(rust[3])
        let requestSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[4]))
        let authorizationMessage = try hex(rust[6])
        let authorizationSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[7]))
        let acknowledgementMessage = try hex(rust[10])
        let acknowledgementSignature = try KagemushaDeviceSignatureV2(rawBytes: hex(rust[11]))

        XCTAssertFalse(key.isValidSignature(requestSignature, for: authorizationMessage))
        XCTAssertFalse(key.isValidSignature(authorizationSignature, for: acknowledgementMessage))
        XCTAssertFalse(key.isValidSignature(acknowledgementSignature, for: requestMessage))

        var substitutedMessage = requestMessage
        substitutedMessage[substitutedMessage.index(before: substitutedMessage.endIndex)] ^= 1
        XCTAssertFalse(key.isValidSignature(requestSignature, for: substitutedMessage))

        var substitutedArchive = try hex(rust[12])
        substitutedArchive.append(0)
        XCTAssertThrowsError(
            try KagemushaRecursiveSpendCodecs.decodeAcknowledgement(substitutedArchive)
        )
    }

    private func rustFixture() throws -> [String] {
        let source = URL(fileURLWithPath: #filePath)
        let repoRoot = source
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let process = Process()
        process.currentDirectoryURL = repoRoot
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = [
            "CARGO_TARGET_DIR=\(repoRoot.appendingPathComponent("target/kotlin-fixture-gen-test").path)",
            "cargo",
            "run",
            "-q",
            "-p",
            "kotlin-fixture-gen",
            "--",
            "kagemusha-device-authority-v2",
        ]
        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()
        let output = stdout.fileHandleForReading.readDataToEndOfFile()
        let error = stderr.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            throw NSError(
                domain: "KagemushaDeviceAuthorityWireParityTests",
                code: Int(process.terminationStatus),
                userInfo: [
                    NSLocalizedDescriptionKey:
                        String(data: error, encoding: .utf8) ?? "Rust fixture generator failed"
                ]
            )
        }
        return try XCTUnwrap(String(data: output, encoding: .utf8))
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: "\n")
            .map(String.init)
    }

    private func fixed32(_ byte: UInt8) -> Data {
        Data(repeating: byte, count: 32)
    }

    private func hex(_ string: String) throws -> Data {
        try XCTUnwrap(Data(hexString: string))
    }

    private func occurrences(of needle: Data, in haystack: Data) -> Int {
        guard !needle.isEmpty, needle.count <= haystack.count else { return 0 }
        var count = 0
        for offset in 0...(haystack.count - needle.count)
            where haystack[offset..<(offset + needle.count)].elementsEqual(needle)
        {
            count += 1
        }
        return count
    }

    private static let deviceID = "iphone17promax-production-secure-enclave"
}
