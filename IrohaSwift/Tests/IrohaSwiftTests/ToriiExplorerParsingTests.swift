import Foundation
import XCTest
@testable import IrohaSwift

final class ToriiExplorerParsingTests: XCTestCase {
    func testExplorerSharedQueryRejectsMalformedCursorAndLimit() {
        for cursor in ["", "padded=", "contains space", String(repeating: "A", count: 4097)] {
            XCTAssertThrowsError(try ToriiListQuery(cursor: cursor).validate())
        }
        XCTAssertThrowsError(try ToriiListQuery(limit: 0).validate())
    }

    func testExplorerSharedPageRequiresCursorAndRejectsRetiredEnvelope() throws {
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self,
            from: Data(#"{"items":[],"next_cursor":"opaque"}"#.utf8))
        XCTAssertEqual(page.nextCursor, "opaque")
        for payload in [
            #"{"items":[]}"#,
            #"{"items":[],"pagination":{"next_cursor":null,"has_more":false}}"#,
            #"{"items":[],"next_cursor":null,"sampled_at_ms":0}"#,
            #"{"items":[],"next_cursor":""}"#,
            #"{"items":[],"next_cursor":null,"total_items":0}"#,
        ] {
            XCTAssertThrowsError(try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self,
                from: Data(payload.utf8)), payload)
        }
    }

    func testCanonicalQuerySelectorsRejectSurroundingWhitespace() {
        let assetId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        let cases: [(String, () throws -> Void)] = [
            (
                "uaid portfolio asset",
                { _ = try ToriiUaidPortfolioQuery(assetId: " \(assetId)").queryItems() }
            ),
        ]

        for (label, action) in cases {
            XCTAssertThrowsError(try action(), label) { error in
                guard case let ToriiClientError.invalidPayload(reason) = error else {
                    return XCTFail("Expected invalidPayload for \(label), got \(error)")
                }
                XCTAssertTrue(
                    reason.contains("surrounding whitespace"),
                    "Expected whitespace diagnostic for \(label), got \(reason)"
                )
            }
        }
    }

    func testExplorerTransferDetailsParsesAsset() throws {
        let json = """
        {
            "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
            "created_at":"2025-01-01T00:00:00Z",
            "kind":"Transfer",
            "box":\(try explorerTransferBoxFixture(sourceAssetId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", destination: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", amount: "10")),
            "transaction_hash":"hash",
            "transaction_status":"Committed",
            "block":1,
            "index":0
        }
        """
        let item = try JSONDecoder().decode(ToriiExplorerInstructionItem.self, from: Data(json.utf8))
        guard let details = item.transferDetails() else {
            return XCTFail("Expected transfer details.")
        }
        switch details {
        case .asset(let asset):
            XCTAssertEqual(asset.destinationAccountId, "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
            XCTAssertEqual(asset.amount, "10")
            XCTAssertEqual(asset.senderAccountId, "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
            XCTAssertEqual(asset.assetDefinitionId, "62Fk4FPcMuLvW5QjDGNF2a4jAmjM")
            XCTAssertNil(details.role(for: "soraQｹﾚﾛhﾖhﾙ2hvﾜr3REｿヱrﾓpFﾁcﾑx2HﾛヱT7ﾓﾇｼRｶLPxWweｴoﾑｾiヰﾀCｸ4ﾂNPVﾅvS8489D"))
            XCTAssertEqual(details.role(for: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), .sender)
            XCTAssertEqual(details.role(for: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), .receiver)
            XCTAssertTrue(details.involvesAccount("soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"))
            XCTAssertTrue(details.involvesAssetDefinition("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"))
            XCTAssertFalse(details.involvesAssetDefinition("61CtjvNd9T3THAR65GsMVHr82Bjc"))
        case .assetBatch:
            XCTFail("Expected asset transfer details.")
        }
    }

    func testExplorerTransferDetailsParsesAssetBatch() throws {
        let secondSender = try explorerAccountFixture(seed: 0x31)
        let secondReceiver = try explorerAccountFixture(seed: 0x32)
        let json = """
        {
            "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
            "created_at":"2025-01-01T00:00:00Z",
            "kind":"Transfer",
            "box":\(try explorerBatchBoxFixture([("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "5"), (secondSender, secondReceiver, "61CtjvNd9T3THAR65GsMVHr82Bjc", "2")])),
            "transaction_hash":"hash",
            "transaction_status":"Committed",
            "block":1,
            "index":0
        }
        """
        let item = try JSONDecoder().decode(ToriiExplorerInstructionItem.self, from: Data(json.utf8))
        guard let details = item.transferDetails() else {
            return XCTFail("Expected transfer details.")
        }
        switch details {
        case .asset:
            XCTFail("Expected batch transfer details.")
        case .assetBatch(let entries):
            XCTAssertEqual(entries.count, 2)
            XCTAssertEqual(entries[0].senderAccountId, "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
            XCTAssertEqual(entries[0].receiverAccountId, "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
            XCTAssertEqual(entries[0].assetDefinitionId, "62Fk4FPcMuLvW5QjDGNF2a4jAmjM")
            XCTAssertEqual(entries[0].amount, "5")
            XCTAssertEqual(entries[1].senderAccountId, secondSender)
            XCTAssertEqual(entries[1].receiverAccountId, secondReceiver)
            XCTAssertEqual(entries[1].assetDefinitionId, "61CtjvNd9T3THAR65GsMVHr82Bjc")
            XCTAssertEqual(entries[1].amount, "2")
            XCTAssertEqual(details.role(for: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), .sender)
            XCTAssertEqual(details.role(for: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), .receiver)
            XCTAssertTrue(details.involvesAccount(secondReceiver))
            XCTAssertTrue(details.involvesAssetDefinition("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"))
            XCTAssertTrue(details.involvesAssetDefinition("61CtjvNd9T3THAR65GsMVHr82Bjc"))
            XCTAssertFalse(details.involvesAssetDefinition("5ywNgSPQ5KyuQh7SwaZmwMW4GTXu"))
        }
    }

    func testExplorerTransferRecordsFiltersByAccountAndAssetDefinition() throws {
        let secondSender = try explorerAccountFixture(seed: 0x31)
        let secondReceiver = try explorerAccountFixture(seed: 0x32)
        let json = """
        {
            "next_cursor":null,
            "items": [
                {
                    "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                    "created_at":"2025-01-01T00:00:00Z",
                    "kind":"Transfer",
                    "box":\(try explorerTransferBoxFixture(sourceAssetId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", destination: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", amount: "10")),
                    "transaction_hash":"hash1",
                    "transaction_status":"Committed",
                    "block":1,
                    "index":0
                },
                {
                    "authority":"\(secondSender)",
                    "created_at":"2025-01-01T00:00:00Z",
                    "kind":"Transfer",
                    "box":\(try explorerBatchBoxFixture([(secondSender, secondReceiver, "61CtjvNd9T3THAR65GsMVHr82Bjc", "2")])),
                    "transaction_hash":"hash2",
                    "transaction_status":"Committed",
                    "block":1,
                    "index":1
                }
            ]
        }
        """
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self, from: Data(json.utf8))
        XCTAssertEqual(page.transferRecords().count, 2)
        XCTAssertEqual(page.transferRecords(matchingAccount: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8").count, 1)
        XCTAssertEqual(page.transferRecords(matchingAccount: secondSender).count, 1)
        XCTAssertEqual(page.transferRecords(assetDefinitionId: "61CtjvNd9T3THAR65GsMVHr82Bjc").count, 1)
        XCTAssertEqual(page.transferRecords(assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM").count, 1)
        XCTAssertEqual(page.transferRecords(matchingAccount: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                                            assetDefinitionId: "61CtjvNd9T3THAR65GsMVHr82Bjc").count, 0)
    }

    func testExplorerTransferSummariesDeriveDirection() throws {
        let json = """
        {
            "next_cursor":null,
            "items": [
                {
                    "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                    "created_at":"2025-01-01T00:00:00Z",
                    "kind":"Transfer",
                    "box":\(try explorerTransferBoxFixture(sourceAssetId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", destination: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", amount: "10")),
                    "transaction_hash":"hash1",
                    "transaction_status":"Committed",
                    "block":1,
                    "index":0
                }
            ]
        }
        """
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self, from: Data(json.utf8))
        let summaries = page.transferSummaries(matchingAccount: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
        XCTAssertEqual(summaries.count, 1)
        let summary = summaries[0]
        XCTAssertEqual(summary.direction, .incoming)
        XCTAssertEqual(summary.senderAccountId, "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
        XCTAssertEqual(summary.receiverAccountId, "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8")
        XCTAssertEqual(summary.assetDefinitionId, "62Fk4FPcMuLvW5QjDGNF2a4jAmjM")
        XCTAssertEqual(summary.amount, "10")
        XCTAssertTrue(summary.isIncoming)
        XCTAssertFalse(summary.isOutgoing)
        XCTAssertFalse(summary.isSelfTransfer)
        XCTAssertEqual(summary.transferIndex, 0)
        XCTAssertEqual(summary.id, "hash1|0|0")
        XCTAssertEqual(summary.direction(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), .incoming)
        XCTAssertEqual(summary.counterpartyAccountId(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
        XCTAssertTrue(summary.isIncoming(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"))
        XCTAssertFalse(summary.isOutgoing(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"))
        XCTAssertFalse(summary.isSelfTransfer(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"))
        XCTAssertEqual(summary.signedAmount(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), "+10")
        XCTAssertEqual(summary.signedAmount(relativeTo: "soraQｹﾚﾛhﾖhﾙ2hvﾜr3REｿヱrﾓpFﾁcﾑx2HﾛヱT7ﾓﾇｼRｶLPxWweｴoﾑｾiヰﾀCｸ4ﾂNPVﾅvS8489D"), "10")
    }

    func testExplorerTransferSummariesDeriveSelfTransfer() throws {
        let json = """
        {
            "next_cursor":null,
            "items": [
                {
                    "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                    "created_at":"2025-01-01T00:00:00Z",
                    "kind":"Transfer",
                    "box":\(try explorerTransferBoxFixture(sourceAssetId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", destination: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", amount: "10")),
                    "transaction_hash":"hash1",
                    "transaction_status":"Committed",
                    "block":1,
                    "index":0
                }
            ]
        }
        """
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self, from: Data(json.utf8))
        let summaries = page.transferSummaries(matchingAccount: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
        XCTAssertEqual(summaries.count, 1)
        let summary = summaries[0]
        XCTAssertEqual(summary.direction, .selfTransfer)
        XCTAssertTrue(summary.isSelfTransfer)
        XCTAssertFalse(summary.isIncoming)
        XCTAssertFalse(summary.isOutgoing)
        XCTAssertEqual(summary.direction(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), .selfTransfer)
        XCTAssertEqual(summary.counterpartyAccountId(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ")
        XCTAssertNil(summary.counterpartyAccountId(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"))
        XCTAssertTrue(summary.isSelfTransfer(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"))
        XCTAssertFalse(summary.isIncoming(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"))
        XCTAssertFalse(summary.isOutgoing(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"))
        XCTAssertEqual(summary.signedAmount(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), "10")
    }

    func testTransferSummarySignedAmountPreservesExistingSign() {
        let outgoing = ToriiExplorerTransferSummary(transactionHash: "hash1",
                                                    block: 1,
                                                    createdAt: "2025-01-01T00:00:00Z",
                                                    status: "Committed",
                                                    authority: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                                                    instructionIndex: 0,
                                                    senderAccountId: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                                                    receiverAccountId: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                                                    assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                                                    amount: "-10",
                                                    direction: .outgoing,
                                                    kind: "Transfer",
                                                    transferIndex: 0)
        XCTAssertEqual(outgoing.signedAmount(relativeTo: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"), "-10")

        let incoming = ToriiExplorerTransferSummary(transactionHash: "hash2",
                                                    block: 1,
                                                    createdAt: "2025-01-01T00:00:00Z",
                                                    status: "Committed",
                                                    authority: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                                                    instructionIndex: 0,
                                                    senderAccountId: "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                                                    receiverAccountId: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                                                    assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
                                                    amount: "+10",
                                                    direction: .incoming,
                                                    kind: "Transfer",
                                                    transferIndex: 0)
        XCTAssertEqual(incoming.signedAmount(relativeTo: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"), "+10")
    }

    func testExplorerTransferSummariesAssignBatchIndices() throws {
        let secondReceiver = try explorerAccountFixture(seed: 0x31)
        let json = """
        {
            "next_cursor":null,
            "items": [
                {
                    "authority":"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
                    "created_at":"2025-01-01T00:00:00Z",
                    "kind":"Transfer",
                    "box":\(try explorerBatchBoxFixture([("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "5"), ("soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ", secondReceiver, "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", "7")])),
                    "transaction_hash":"hash1",
                    "transaction_status":"Committed",
                    "block":1,
                    "index":0
                }
            ]
        }
        """
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self, from: Data(json.utf8))
        let summaries = page.transferSummaries()
        XCTAssertEqual(summaries.count, 2)
        XCTAssertEqual(summaries[0].transferIndex, 0)
        XCTAssertEqual(summaries[1].transferIndex, 1)
        XCTAssertEqual(summaries[0].id, "hash1|0|0")
        XCTAssertEqual(summaries[1].id, "hash1|0|1")
    }

    // MARK: - Mint / Burn instruction parsing

    func testExplorerMintInstructionParsedAsSummary() throws {
        // Real Mint response from Iroha explorer API
        let json = """
        {
            "next_cursor":null,
            "items":[{
                "authority":"soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                "created_at":"2026-03-17T14:07:35.576Z",
                "kind":"Mint",
                "box":\(try explorerTransferBoxFixture(sourceAssetId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", destination: "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8", amount: "500", kind: "Mint")),
                "transaction_hash":"9bca4ad18474058cbbad5bbc49e5e11cf58d90fc28b094ac8f8963a5116fdff5",
                "transaction_status":"Committed",
                "block":17,
                "index":0
            }]
        }
        """
        let page = try JSONDecoder().decode(ToriiPage<ToriiExplorerInstructionItem>.self, from: Data(json.utf8))
        XCTAssertEqual(page.items.count, 1)

        let item = page.items[0]
        XCTAssertEqual(item.kind, "Mint")

        // transferDetails() should parse Mint payloads
        let details = item.transferDetails()
        XCTAssertNotNil(details, "transferDetails() should parse Mint instructions")

        // Generate summaries relative to the mint recipient
        let accountId = "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8"
        let summaries = page.transferSummaries(relativeTo: accountId)
        XCTAssertEqual(summaries.count, 1, "Mint should produce exactly 1 summary")

        let summary = summaries[0]
        XCTAssertEqual(summary.kind, "Mint")
        XCTAssertEqual(summary.amount, "500")
        XCTAssertEqual(summary.direction, .incoming, "Mint should always be incoming")
        XCTAssertEqual(summary.status, "Committed")
        XCTAssertEqual(summary.transactionHash, "9bca4ad18474058cbbad5bbc49e5e11cf58d90fc28b094ac8f8963a5116fdff5")
        // assetDefinitionId should remain in canonical Base58 form
        XCTAssertFalse(summary.assetDefinitionId.isEmpty)
        XCTAssertFalse(summary.assetDefinitionId.contains(":"),
                       "assetDefinitionId should decode to unprefixed Base58 form")
        // receiverAccountId should be extracted from the canonical asset ID
        XCTAssertFalse(summary.receiverAccountId.isEmpty, "receiverAccountId should not be empty")
    }

}
