import Foundation
import XCTest
@testable import IrohaSwift

final class SorafsReplicationInstructionBuildersTests: XCTestCase {
    private let orderId = String(repeating: "2b", count: 32)
    private let providerId = String(repeating: "10", count: 32)
    private let providerOwner =
        "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"
    private let policyId = String(repeating: "21", count: 32)
    private let predecessorDigest = String(repeating: "32", count: 32)
    private let policyDigest = String(repeating: "43", count: 32)
    private let blockHash = String(repeating: "54", count: 32)
    private let archiveId = String(repeating: "cd", count: 32)

    private func completionAuthority(
        revision: UInt64 = 2,
        predecessorDigest: String? = nil,
        providerOwner: String? = nil,
        completionSigner: String? = nil
    ) throws -> SorafsProviderIngestCompletionAuthorityV1 {
        try SorafsProviderIngestCompletionAuthorityV1(
            providerOwner: providerOwner ?? self.providerOwner,
            completionSigner: completionSigner ?? self.providerOwner,
            signerPolicy: SorafsProviderIngestCompletionSignerPolicyV1(
                policyId: policyId,
                revision: revision,
                predecessorDigest: predecessorDigest ?? self.predecessorDigest,
                policyDigest: policyDigest
            )
        )
    }

    private func finalizedAnchor(
        height: UInt64 = 41
    ) throws -> SorafsProviderIngestFinalizedAnchorV1 {
        try SorafsProviderIngestFinalizedAnchorV1(
            height: height,
            blockHash: blockHash
        )
    }

    func testIssueUsesExactRustFieldsAndValidatesFixture() throws {
        let fixture = try replicationFixture()
        let instruction = try SorafsReplicationInstructionBuilders.issueReplicationOrder(
            orderId: orderId,
            orderPayload: fixture,
            issuedEpoch: 20,
            deadlineEpoch: 28
        )
        let outer = try XCTUnwrap(
            JSONSerialization.jsonObject(with: instruction.data) as? [String: Any]
        )
        XCTAssertEqual(Set(outer.keys), ["IssueReplicationOrder"])
        let body = try XCTUnwrap(outer["IssueReplicationOrder"] as? [String: Any])
        XCTAssertEqual(
            Set(body.keys),
            [
                "order_id",
                "order_payload",
                "issued_epoch",
                "deadline_epoch",
                "musubi_archive",
            ]
        )
        XCTAssertEqual(body["order_id"] as? String, orderId)
        XCTAssertEqual(body["order_payload"] as? String, fixture.base64EncodedString())
        XCTAssertEqual((body["issued_epoch"] as? NSNumber)?.uint64Value, 20)
        XCTAssertEqual((body["deadline_epoch"] as? NSNumber)?.uint64Value, 28)
        XCTAssertTrue(body["musubi_archive"] is NSNull)

        let summary = try SorafsReplicationInstructionBuilders.validateOrderPayloadV1(
            fixture,
            expectedOrderId: orderId
        )
        XCTAssertEqual(summary.orderId, orderId)
        XCTAssertEqual(summary.targetReplicas, 2)
        XCTAssertEqual(summary.providerIds, [
            String(repeating: "10", count: 32),
            String(repeating: "11", count: 32),
        ])
        XCTAssertEqual(
            try SorafsReplicationInstructionBuilders.decode(instruction),
            .issue(try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: fixture,
                issuedEpoch: 20,
                deadlineEpoch: 28
            ))
        )
    }

    func testIssueMusubiArchiveHexAndNoneRoundTripThroughSchemaClosedModelJSON() throws {
        let fixture = try replicationFixture()
        let bound = try SorafsReplicationInstructionBuilders.issueReplicationOrder(
            orderId: orderId,
            orderPayload: fixture,
            issuedEpoch: 20,
            deadlineEpoch: 28,
            musubiArchiveId: archiveId
        )
        let outer = try XCTUnwrap(
            JSONSerialization.jsonObject(with: bound.data) as? [String: Any]
        )
        let body = try XCTUnwrap(outer["IssueReplicationOrder"] as? [String: Any])
        XCTAssertEqual(body["musubi_archive"] as? String, archiveId)
        XCTAssertEqual(
            try SorafsReplicationInstructionBuilders.decode(bound),
            .issue(try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: fixture,
                issuedEpoch: 20,
                deadlineEpoch: 28,
                musubiArchiveId: archiveId
            ))
        )

        let ordinary = try SorafsReplicationInstructionBuilders.issueReplicationOrder(
            orderId: orderId,
            orderPayloadBase64: fixture.base64EncodedString(),
            issuedEpoch: 20,
            deadlineEpoch: 28
        )
        guard case let .issue(decoded) = try SorafsReplicationInstructionBuilders.decode(ordinary)
        else {
            return XCTFail("expected IssueReplicationOrder")
        }
        XCTAssertNil(decoded.musubiArchiveId)
    }

    func testIssueDecodeRejectsRetiredMalformedAndUnknownFieldShapes() throws {
        let fixture = try replicationFixture()
        let common: [String: Any] = [
            "order_id": orderId,
            "order_payload": fixture.base64EncodedString(),
            "issued_epoch": 20,
            "deadline_epoch": 28,
        ]
        let retiredFourField = try NoritoJSON.fromJSONObject([
            "IssueReplicationOrder": common,
        ])
        XCTAssertThrowsError(
            try SorafsReplicationInstructionBuilders.decode(retiredFourField)
        )

        var unknownBody = common
        unknownBody["musubi_archive"] = NSNull()
        unknownBody["legacy_archive"] = archiveId
        let unknown = try NoritoJSON.fromJSONObject([
            "IssueReplicationOrder": unknownBody,
        ])
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(unknown))

        for malformed: Any in [
            archiveId.uppercased(),
            String(repeating: "00", count: 32),
            String(repeating: "cd", count: 31),
            [archiveId],
        ] {
            var malformedBody = common
            malformedBody["musubi_archive"] = malformed
            let instruction = try NoritoJSON.fromJSONObject([
                "IssueReplicationOrder": malformedBody,
            ])
            XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(instruction))
        }

        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: fixture,
                issuedEpoch: 20,
                deadlineEpoch: 28,
                musubiArchiveId: archiveId.uppercased()
            )
        )
    }

    func testCompleteIsProviderSpecificAndDecodingIsSchemaClosed() throws {
        let instruction = try SorafsReplicationInstructionBuilders.completeReplicationOrder(
            orderId: orderId,
            providerId: providerId,
            completionEpoch: 27,
            expectedAuthority: completionAuthority(),
            expectedAssignmentRevision: 3,
            finalizedAnchor: finalizedAnchor()
        )
        let outer = try XCTUnwrap(
            JSONSerialization.jsonObject(with: instruction.data) as? [String: Any]
        )
        let body = try XCTUnwrap(
            outer["CompleteReplicationOrder"] as? [String: Any]
        )
        XCTAssertEqual(
            Set(body.keys),
            [
                "order_id",
                "provider_id",
                "completion_epoch",
                "expected_authority",
                "expected_assignment_revision",
                "finalized_anchor",
            ]
        )
        let authority = try XCTUnwrap(body["expected_authority"] as? [String: Any])
        XCTAssertEqual(authority["provider_owner"] as? String, providerOwner)
        XCTAssertEqual(authority["completion_signer"] as? String, providerOwner)
        let policy = try XCTUnwrap(authority["signer_policy"] as? [String: Any])
        XCTAssertEqual(policy["policy_id"] as? String, policyId)
        XCTAssertEqual((policy["revision"] as? NSNumber)?.uint64Value, 2)
        XCTAssertEqual(policy["predecessor_digest"] as? String, predecessorDigest)
        XCTAssertEqual(policy["policy_digest"] as? String, policyDigest)
        XCTAssertEqual(
            (body["expected_assignment_revision"] as? NSNumber)?.uint64Value,
            3
        )
        let anchor = try XCTUnwrap(body["finalized_anchor"] as? [String: Any])
        XCTAssertEqual((anchor["height"] as? NSNumber)?.uint64Value, 41)
        XCTAssertEqual(anchor["block_hash"] as? String, blockHash)
        let decoded = try SorafsReplicationInstructionBuilders.decode(instruction)
        XCTAssertEqual(
            decoded,
            .complete(try SorafsCompleteReplicationOrderInstruction(
                orderId: orderId,
                providerId: providerId,
                completionEpoch: 27,
                expectedAuthority: completionAuthority(),
                expectedAssignmentRevision: 3,
                finalizedAnchor: finalizedAnchor()
            ))
        )

        let legacy = try NoritoJSON.fromJSONObject([
            "CompleteReplicationOrder": [
                "order_id": orderId,
                "provider_id": providerId,
                "completion_epoch": 27,
            ],
        ])
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(legacy))

        let confused = try NoritoJSON.fromJSONObject([
            "CompleteReplicationOrder": [
                "order_id": orderId,
                "provider_id": providerId,
                "completion_epoch": 27,
                "expected_authority": authority,
                "expected_assignment_revision": 3,
                "finalized_anchor": anchor,
                "relayer": "not-an-authority",
            ],
        ])
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(confused))
        XCTAssertThrowsError(
            try SorafsCompleteReplicationOrderInstruction(
                orderId: orderId,
                providerId: String(repeating: "00", count: 32),
                completionEpoch: 27,
                expectedAuthority: completionAuthority(),
                expectedAssignmentRevision: 3,
                finalizedAnchor: finalizedAnchor()
            )
        )
        XCTAssertThrowsError(
            try SorafsCompleteReplicationOrderInstruction(
                orderId: orderId.uppercased(),
                providerId: providerId,
                completionEpoch: 27,
                expectedAuthority: completionAuthority(),
                expectedAssignmentRevision: 3,
                finalizedAnchor: finalizedAnchor()
            )
        )
        XCTAssertThrowsError(
            try SorafsCompleteReplicationOrderInstruction(
                orderId: orderId,
                providerId: providerId,
                completionEpoch: 27,
                expectedAuthority: completionAuthority(),
                expectedAssignmentRevision: 0,
                finalizedAnchor: finalizedAnchor()
            )
        )
        XCTAssertThrowsError(try finalizedAnchor(height: 0))
        XCTAssertThrowsError(
            try completionAuthority(providerOwner: " \(providerOwner)")
        )
        XCTAssertThrowsError(
            try SorafsProviderIngestCompletionSignerPolicyV1(
                policyId: policyId,
                revision: 2,
                predecessorDigest: nil,
                policyDigest: policyDigest
            )
        )
    }

    func testIssueRejectsInvalidTargetAssignmentsAndDeadline() throws {
        let fixture = try replicationFixture()
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayloadBase64: fixture.base64EncodedString() + "\n",
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: String(repeating: "ac", count: 32),
                orderPayload: fixture,
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: Data(
                    repeating: 0,
                    count: sorafsReplicationOrderMaxPayloadBytesV1 + 1
                ),
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: fixture,
                issuedEpoch: 2,
                deadlineEpoch: 2
            )
        )

        let duplicateProvider = try mutate(
            fixture,
            replacing: Data(repeating: 0x11, count: 32),
            with: Data(repeating: 0x10, count: 32)
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: duplicateProvider,
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )

        let zeroTarget = try mutate(
            fixture,
            replacing: Data([0x02, 0x02, 0x00]),
            with: Data([0x02, 0x00, 0x00])
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: zeroTarget,
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )

        let invalidDeadline = try mutate(
            fixture,
            replacing: littleEndian(1_700_086_400),
            with: littleEndian(1_700_000_000)
        )
        XCTAssertThrowsError(
            try SorafsIssueReplicationOrderInstruction(
                orderId: orderId,
                orderPayload: invalidDeadline,
                issuedEpoch: 1,
                deadlineEpoch: 2
            )
        )
    }

    func testExpireRejectsUnknownFieldsAndNegativeDecodedEpoch() throws {
        let expire = try SorafsReplicationInstructionBuilders.expireReplicationOrder(
            orderId: orderId,
            expirationEpoch: 29
        )
        XCTAssertEqual(
            try SorafsReplicationInstructionBuilders.decode(expire),
            .expire(try SorafsExpireReplicationOrderInstruction(
                orderId: orderId,
                expirationEpoch: 29
            ))
        )

        let unknown = try NoritoJSON.fromJSONObject([
            "ExpireReplicationOrder": [
                "order_id": orderId,
                "expiration_epoch": 29,
                "legacy": true,
            ],
        ])
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(unknown))

        let negative = try NoritoJSON.fromJSONObject([
            "ExpireReplicationOrder": [
                "order_id": orderId,
                "expiration_epoch": -1,
            ],
        ])
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(negative))
    }

    func testDecodedEpochPreservesFullWidthUnsignedIntegers() throws {
        let epochs: [UInt64] = [0, 1, 9_007_199_254_740_993, UInt64(Int64.max), UInt64.max]
        for epoch in epochs {
            let instruction = try SorafsReplicationInstructionBuilders.expireReplicationOrder(
                orderId: orderId,
                expirationEpoch: epoch
            )
            XCTAssertEqual(
                try SorafsReplicationInstructionBuilders.decode(instruction),
                .expire(try SorafsExpireReplicationOrderInstruction(
                    orderId: orderId,
                    expirationEpoch: epoch
                ))
            )
        }
    }

    func testDecodedEpochRejectsBooleanFractionNegativeOverflowStringAndNull() throws {
        let invalidLiterals = [
            "true", "false", "-1", "-0", "-0.0", "0.5", "1.5", "0.0", "1.0",
            "1e0", "1E+0", "1e-0", "1.0000000000000001", "0.99999999999999999",
            "2.0000000000000001", "18446744073709551616", "\"1\"", "null",
        ]
        for literal in invalidLiterals {
            let instruction = try NoritoJSON(data: Data(
                #"{"ExpireReplicationOrder":{"order_id":"\#(orderId)","expiration_epoch":\#(literal)}}"#.utf8
            ))
            XCTAssertThrowsError(
                try SorafsReplicationInstructionBuilders.decode(instruction),
                literal
            ) { error in
                XCTAssertEqual(
                    error as? SorafsReplicationInstructionBuilderError,
                    .invalidInstruction(reason: "expiration_epoch must be a non-negative u64")
                )
            }
        }
    }

    func testDecodedIssueEpochsRejectRoundedFractionalTokens() throws {
        let instruction = try SorafsReplicationInstructionBuilders.issueReplicationOrder(
            orderId: orderId,
            orderPayload: replicationFixture(),
            issuedEpoch: 20,
            deadlineEpoch: 28
        )
        let json = String(decoding: instruction.data, as: UTF8.self)
        for (field, value) in [("issued_epoch", "20"), ("deadline_epoch", "28")] {
            let original = "\"\(field)\":\(value)"
            XCTAssertEqual(json.components(separatedBy: original).count, 2)
            let malformed = json.replacingOccurrences(
                of: original,
                with: "\"\(field)\":\(value).000000000000001"
            )
            XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(
                NoritoJSON(data: Data(malformed.utf8))
            ), field) { error in
                XCTAssertEqual(
                    error as? SorafsReplicationInstructionBuilderError,
                    .invalidInstruction(reason: "\(field) must be a non-negative u64")
                )
            }
        }
    }

    func testDecodedCompletionCoordinatesRejectRoundedFractionalTokens() throws {
        let instruction = try SorafsReplicationInstructionBuilders.completeReplicationOrder(
            orderId: orderId,
            providerId: providerId,
            completionEpoch: 27,
            expectedAuthority: completionAuthority(),
            expectedAssignmentRevision: 3,
            finalizedAnchor: finalizedAnchor()
        )
        let json = String(decoding: instruction.data, as: UTF8.self)
        for (field, value) in [
            ("completion_epoch", "27"), ("expected_assignment_revision", "3"),
            ("revision", "2"), ("height", "41"),
        ] {
            let original = "\"\(field)\":\(value)"
            XCTAssertEqual(json.components(separatedBy: original).count, 2)
            let malformed = json.replacingOccurrences(
                of: original,
                with: "\"\(field)\":\(value).0000000000000001"
            )
            XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(
                NoritoJSON(data: Data(malformed.utf8))
            ), field) { error in
                XCTAssertEqual(
                    error as? SorafsReplicationInstructionBuilderError,
                    .invalidInstruction(reason: "\(field) must be a non-negative u64")
                )
            }
        }
    }

    func testDecodedCompletionCoordinatesPreserveOneAndUInt64Maximum() throws {
        for value in [UInt64(1), UInt64.max] {
            let authority = try SorafsProviderIngestCompletionAuthorityV1(
                providerOwner: providerOwner,
                completionSigner: providerOwner,
                signerPolicy: SorafsProviderIngestCompletionSignerPolicyV1(
                    policyId: policyId,
                    revision: value,
                    predecessorDigest: value == 1 ? nil : predecessorDigest,
                    policyDigest: policyDigest
                )
            )
            let completion = try SorafsCompleteReplicationOrderInstruction(
                orderId: orderId,
                providerId: providerId,
                completionEpoch: value,
                expectedAuthority: authority,
                expectedAssignmentRevision: value,
                finalizedAnchor: finalizedAnchor(height: value)
            )
            XCTAssertEqual(
                try SorafsReplicationInstructionBuilders.decode(completion.noritoJSON()),
                .complete(completion)
            )
        }
    }

    func testDecodedEpochUsesUnescapedJSONKeyPath() throws {
        let instruction = try NoritoJSON(data: Data(
            #"{"ExpireReplicat\u0069onOrder":{"order_id":"\#(orderId)","expirat\u0069on_epoch":18446744073709551615}}"#.utf8
        ))
        XCTAssertEqual(
            try SorafsReplicationInstructionBuilders.decode(instruction),
            .expire(try SorafsExpireReplicationOrderInstruction(
                orderId: orderId,
                expirationEpoch: UInt64.max
            ))
        )
    }

    func testDecodedEpochRejectsDuplicateNumericKeys() throws {
        let instruction = try NoritoJSON(data: Data(
            #"{"ExpireReplicationOrder":{"order_id":"\#(orderId)","expiration_epoch":1,"expirat\u0069on_epoch":1.0000000000000001}}"#.utf8
        ))
        XCTAssertThrowsError(try SorafsReplicationInstructionBuilders.decode(instruction)) { error in
            XCTAssertEqual(
                error as? SorafsReplicationInstructionBuilderError,
                .invalidInstruction(reason: "expected valid JSON with unique object keys")
            )
        }
    }

    private func replicationFixture() throws -> Data {
        let testFile = URL(fileURLWithPath: #filePath)
        let url = testFile
            .deletingLastPathComponent()
            .appendingPathComponent(
                "../../../fixtures/sorafs_manifest/replication_order/order_v1.to"
            )
            .standardizedFileURL
        return try Data(contentsOf: url)
    }

    private func mutate(
        _ fixture: Data,
        replacing needle: Data,
        with replacement: Data
    ) throws -> Data {
        XCTAssertEqual(needle.count, replacement.count)
        var mutated = fixture
        let searchRange = NoritoHeader.encodedLength..<mutated.count
        let range = try XCTUnwrap(mutated.range(of: needle, in: searchRange))
        XCTAssertNil(mutated.range(of: needle, in: range.upperBound..<mutated.count))
        mutated.replaceSubrange(range, with: replacement)
        let body = mutated.subdata(in: NoritoHeader.encodedLength..<mutated.count)
        mutated.replaceSubrange(31..<39, with: littleEndian(crc64ECMA(body)))
        return mutated
    }

    private func littleEndian(_ value: UInt64) -> Data {
        var encoded = value.littleEndian
        return withUnsafeBytes(of: &encoded) { Data($0) }
    }
}
