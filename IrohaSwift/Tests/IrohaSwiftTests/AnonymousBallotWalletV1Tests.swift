import Foundation
import XCTest
@testable import IrohaSwift

final class AnonymousBallotWalletV1Tests: XCTestCase {
    private struct Enrollment: Decodable {
        let network: String
        let account: String
        let assignment: String
    }

    private var checkout: URL {
        (0..<4).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
            .resolvingSymlinksInPath()
    }

    private func fixture(_ name: String) throws -> Data {
        try Data(contentsOf: checkout.appendingPathComponent("fixtures/governance/anonymous_ballot_http_v1/" + name))
    }

    private func withSeat(_ action: (AnonymousBallotWalletV1, URL, Enrollment) throws -> Void) throws {
        let fs = FileManager.default
        // SwiftPM can redirect TMPDIR inside target/. Keep live credentials out of build outputs.
        var temporary = fs.temporaryDirectory.resolvingSymlinksInPath()
        if temporary.path == checkout.path || temporary.path.hasPrefix(checkout.path + "/") {
            temporary = URL(fileURLWithPath: NSHomeDirectory(), isDirectory: true).resolvingSymlinksInPath()
        }
        let root = temporary.appendingPathComponent(UUID().uuidString)
        guard !root.path.hasPrefix(checkout.path + "/") else {
            throw AnonymousBallotWalletErrorV1.invalidInput
        }
        try fs.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { XCTAssertNoThrow(try fs.removeItem(at: root)) }
        try action(AnonymousBallotWalletV1(), root.appendingPathComponent("seat"),
                   JSONDecoder().decode(Enrollment.self, from: fixture("wallet.json")))
    }

    func testUnavailableBridgeRefusesWalletEvenWithResolvableProcessSymbols() {
        let bridge = NoritoNativeBridge.shared
        bridge.overrideBridgeAvailabilityForTests(false)
        defer { bridge.overrideBridgeAvailabilityForTests(nil) }
        XCTAssertThrowsError(try AnonymousBallotWalletV1()) { error in
            XCTAssertEqual(error as? AnonymousBallotWalletErrorV1, .bridgeUnavailable)
        }
    }

    func testEnrollmentRecoversExactlyTheSamePublicDraft() throws {
        try withSeat { wallet, directory, input in
            func register() throws -> AnonymousBallotJobV1<AnonymousBallotRegistrationV1> {
                try wallet.startRegistration(directory: directory, network: input.network, account: input.account,
                                             body: fixture("body.nrt"), assignmentHex: input.assignment)
            }
            let job = try register()
            let first = try job.finish()
            XCTAssertThrowsError(try job.finish())
            XCTAssertFalse(job.cancel())
            let expected = try ToriiParliamentAPIV1.checkAnonymousDraft(
                .credentials, instruction: first.instructionJSON, expectedFrame: first.expectedFrame
            )
            XCTAssertTrue(expected.wireId.hasSuffix(".credential.register.v1"))
            let retry = try register().finish()
            XCTAssertEqual(first.instructionJSON, retry.instructionJSON)
            XCTAssertEqual(first.expectedFrame, retry.expectedFrame)
        }
    }

    func testUnpublishedResultsCanBeCancelledOrDiscarded() throws {
        try withSeat { wallet, directory, input in
            let job = try wallet.startRegistration(directory: directory, network: input.network, account: input.account,
                                                   body: fixture("body.nrt"), assignmentHex: input.assignment)
            XCTAssertTrue(job.cancel())
            XCTAssertThrowsError(try job.finish())
            let other = try wallet.startRegistration(directory: directory, network: input.network, account: input.account,
                                                     body: fixture("body.nrt"), assignmentHex: input.assignment)
            other.close()
            other.close()
            XCTAssertFalse(other.cancel())
            XCTAssertThrowsError(try other.finish())
        }
    }

    func testDisclosureAndChoiceRemainBoundToTheBoard() throws {
        try withSeat { wallet, directory, input in
            let board = try fixture("board.nrt")
            let text = try wallet.disclosure(network: input.network, authenticatedSeal: board, currentBoard: board)
            XCTAssertTrue(text.contains("running counts are public") && text.contains("Network metadata"))
            XCTAssertThrowsError(try wallet.disclosure(network: input.network, authenticatedSeal: board,
                                                       currentBoard: board.dropLast()))
            XCTAssertThrowsError(try wallet.disclosure(network: input.network, authenticatedSeal: board,
                                                       currentBoard: Data(count: 1_048_577)))
            XCTAssertThrowsError(try wallet.startBallot(directory: directory, network: input.network, authenticatedSeal: board,
                                                       currentBoard: board, choice: .aye,
                                                       acknowledgedDisclosure: text + "!").finish())
            XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
        }
    }
}
