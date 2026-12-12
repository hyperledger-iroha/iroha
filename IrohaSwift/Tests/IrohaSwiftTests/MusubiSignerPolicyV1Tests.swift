import Foundation
import CryptoKit
import XCTest
@testable import IrohaSwift

/// The `signer_policy` carried after the approvals of the three Musubi records
/// (`specs/account_id_commitment.md` section 6.2), and the approval binding that uses it.
final class MusubiSignerPolicyV1Tests: XCTestCase {
    private let challenge = Data("musubi signer policy approval".utf8)

    private func privateKey(_ seed: UInt8) throws -> Curve25519.Signing.PrivateKey {
        try Curve25519.Signing.PrivateKey(rawRepresentation: Data(repeating: seed, count: 32))
    }

    private func multihash(_ key: Curve25519.Signing.PrivateKey) -> String {
        CanonicalNorito.publicKeyMultihash(algorithm: .ed25519, payload: key.publicKey.rawRepresentation)
    }

    /// Three Ed25519 members in canonical order (algorithm name, then key bytes), weights 1 to 3.
    private func canonicalMembers() throws -> [(Curve25519.Signing.PrivateKey, MusubiSignerPolicyMemberV1)] {
        try [UInt8(0x31), 0x32, 0x33].map { seed in
            let key = try privateKey(seed)
            return (key, try MusubiSignerPolicyMemberV1(publicKey: multihash(key), weight: UInt16(seed - 0x30)))
        }.sorted {
            $0.0.publicKey.rawRepresentation.lexicographicallyPrecedes($1.0.publicKey.rawRepresentation)
        }
    }

    private func approval(_ key: Curve25519.Signing.PrivateKey) throws -> MusubiControllerApprovalV1 {
        try MusubiControllerApprovalV1(
            publicKey: multihash(key),
            signature: key.signature(for: challenge).hexEncodedString().uppercased()
        )
    }

    func testPolicyFollowsTheRustMultisigPolicyRules() throws {
        let members = try canonicalMembers().map(\.1)
        let policy = try MusubiSignerPolicyV1(threshold: 2, members: members)
        XCTAssertEqual(policy.version, 1)
        XCTAssertEqual(policy.members.map(\.publicKey), members.map(\.publicKey))

        XCTAssertThrowsError(try MusubiSignerPolicyV1(threshold: 0, members: members))
        XCTAssertThrowsError(try MusubiSignerPolicyV1(threshold: 7, members: members))
        XCTAssertThrowsError(try MusubiSignerPolicyV1(threshold: 1, members: []))
        XCTAssertThrowsError(try MusubiSignerPolicyV1(threshold: 2, members: members.reversed()))
        XCTAssertThrowsError(try MusubiSignerPolicyV1(threshold: 2, members: [members[0], members[0]]))
        let key = try multihash(privateKey(0x31))
        XCTAssertThrowsError(try MusubiSignerPolicyMemberV1(publicKey: key, weight: 0))
        let nonCanonical = String(key.prefix(6)) + key.dropFirst(6).lowercased()
        XCTAssertNotEqual(nonCanonical, key)
        XCTAssertThrowsError(try MusubiSignerPolicyMemberV1(publicKey: nonCanonical, weight: 1))
    }

    func testPolicyJSONIsTheRustMultisigPolicyObject() throws {
        let policy = try MusubiSignerPolicyV1(threshold: 2, members: canonicalMembers().map(\.1))
        let encoded = try JSONEncoder().encode(policy)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["version", "threshold", "members"])
        XCTAssertEqual(object["version"] as? Int, 1)
        XCTAssertEqual(object["threshold"] as? Int, 2)
        let members = try XCTUnwrap(object["members"] as? [[String: Any]])
        XCTAssertEqual(members.map { Set($0.keys) }, Array(repeating: ["public_key", "weight"], count: 3))
        XCTAssertEqual(members.compactMap { $0["public_key"] as? String }, policy.members.map(\.publicKey))
        XCTAssertEqual(members.compactMap { $0["weight"] as? Int }, policy.members.map { Int($0.weight) })
        XCTAssertEqual(try JSONDecoder().decode(MusubiSignerPolicyV1.self, from: encoded), policy)

        var otherVersion = object
        otherVersion["version"] = 2
        XCTAssertThrowsError(try JSONDecoder().decode(
            MusubiSignerPolicyV1.self, from: JSONSerialization.data(withJSONObject: otherVersion)))
        var extra = object
        extra["extra"] = 1
        XCTAssertThrowsError(try JSONDecoder().decode(
            MusubiSignerPolicyV1.self, from: JSONSerialization.data(withJSONObject: extra)))
    }

    /// The policy bytes, built here byte by byte: version field, `u16` threshold field, then the
    /// member sequence (`u64` count, each member a field of its `PublicKey` const vector and its
    /// `u16` weight). Compact fields carry a varint length; const-vector bytes are framed singly.
    func testPolicyBytesFollowTheMultisigPolicyLayout() throws {
        let key = try privateKey(0x31)
        let policy = try MusubiSignerPolicyV1(
            threshold: 1,
            members: [MusubiSignerPolicyMemberV1(publicKey: multihash(key), weight: 1)]
        )
        func field(_ bytes: [UInt8]) -> [UInt8] {
            precondition(bytes.count < 0x80)
            return [UInt8(bytes.count)] + bytes
        }
        let tagged: [UInt8] = [SigningAlgorithm.ed25519.noritoDiscriminant]
            + [UInt8](key.publicKey.rawRepresentation)
        let framed: [UInt8] = tagged.flatMap { byte -> [UInt8] in [1, byte] }
        let constVec: [UInt8] = [UInt8(tagged.count), 0, 0, 0, 0, 0, 0, 0] + framed
        let member: [UInt8] = [0x4a] + constVec + field([1, 0])
        let sequence: [UInt8] = [1, 0, 0, 0, 0, 0, 0, 0] + field(member)
        let expected = field([1]) + field([1, 0]) + field(sequence)
        XCTAssertEqual(constVec.count, 0x4a)
        XCTAssertEqual([UInt8](try musubiSignerPolicyBareV1(policy)), expected)
    }

    /// The multisig account id commits to the policy a record carries (`AccountId::new_multisig`,
    /// `specs/account_id_commitment.md` section 3); the id holds none of the policy's bytes.
    func testPolicyCommitsToTheMultisigAccountId() throws {
        let policy = try MusubiSignerPolicyV1(threshold: 2, members: canonicalMembers().map(\.1))
        let expected = try AccountIdBytes.multisig(
            version: policy.version,
            threshold: policy.threshold,
            members: policy.members.map {
                AccountIdCommitmentMember(
                    algorithm: $0.algorithm.wireName,
                    publicKey: Data($0.publicKeyPayload),
                    weight: $0.weight
                )
            }
        )
        XCTAssertEqual(try policy.accountAddress().idBytes, expected)
        XCTAssertEqual(AccountIdCodec.encode(try policy.accountAddress()), NoritoLayoutCodec.encodeBytesVec(expected.bytes, layout: .compact))
    }

    func testApprovalsBindTheCompletionSignerThroughTheCarriedPolicy() throws {
        let members = try canonicalMembers()
        let policy = try MusubiSignerPolicyV1(threshold: 3, members: members.map(\.1))
        let multisig = try policy.accountAddress().toI105(networkPrefix: 753)
        let single = try AccountAddress.fromAccount(
            publicKey: members[0].0.publicKey.rawRepresentation, algorithm: "ed25519"
        ).toI105(networkPrefix: 753)
        func attestation(
            signer: String,
            approvals: [MusubiControllerApprovalV1],
            signerPolicy: MusubiSignerPolicyV1?
        ) throws -> MusubiProviderBundleVerificationAttestationV1 {
            try MusubiProviderBundleVerificationAttestationV1(
                payload: MusubiProviderBundleVerificationPayloadV1(binding: binding(signer)),
                approvals: approvals.sorted(),
                signerPolicy: signerPolicy
            )
        }
        func accepts(_ value: MusubiProviderBundleVerificationAttestationV1) {
            XCTAssertNoThrow(try RegisterMusubiProviderBundleAttestationV1(
                attestation: value, expectedLocationRevision: 1))
        }
        func refuses(_ value: MusubiProviderBundleVerificationAttestationV1) {
            XCTAssertThrowsError(try RegisterMusubiProviderBundleAttestationV1(
                attestation: value, expectedLocationRevision: 1))
        }
        let weightThree = try members.filter { $0.1.weight == 3 }.map { try approval($0.0) }
        let weightTwo = try members.filter { $0.1.weight == 2 }.map { try approval($0.0) }
        let weightOneAndTwo = try members.filter { $0.1.weight < 3 }.map { try approval($0.0) }

        // A multisig signer carries the policy that builds its account id.
        accepts(try attestation(signer: multisig, approvals: weightThree, signerPolicy: policy))
        accepts(try attestation(signer: multisig, approvals: weightOneAndTwo, signerPolicy: policy))
        refuses(try attestation(signer: multisig, approvals: weightTwo, signerPolicy: policy))
        refuses(try attestation(signer: multisig, approvals: weightThree, signerPolicy: nil))
        let otherPolicy = try MusubiSignerPolicyV1(threshold: 2, members: members.map(\.1))
        refuses(try attestation(signer: multisig, approvals: weightThree, signerPolicy: otherPolicy))
        let outsider = try privateKey(0x34)
        refuses(try attestation(signer: multisig, approvals: weightThree + [approval(outsider)], signerPolicy: policy))

        // A single-key signer carries no policy and exactly one approval by its own key.
        accepts(try attestation(signer: single, approvals: [approval(members[0].0)], signerPolicy: nil))
        refuses(try attestation(signer: single, approvals: [approval(members[1].0)], signerPolicy: nil))
        refuses(try attestation(
            signer: single, approvals: [approval(members[0].0), approval(members[1].0)], signerPolicy: nil))
        let singleMemberPolicy = try MusubiSignerPolicyV1(threshold: 1, members: [members[0].1])
        refuses(try attestation(signer: single, approvals: [approval(members[0].0)], signerPolicy: singleMemberPolicy))
    }

    func testAttestationJSONAndBytesCarryTheSignerPolicyAfterTheApprovals() throws {
        let members = try canonicalMembers()
        let policy = try MusubiSignerPolicyV1(threshold: 3, members: members.map(\.1))
        let multisig = try policy.accountAddress().toI105(networkPrefix: 753)
        let payload = try MusubiProviderBundleVerificationPayloadV1(binding: binding(multisig))
        let approvals = try [approval(members.first { $0.1.weight == 3 }!.0)]
        let withPolicy = try MusubiProviderBundleVerificationAttestationV1(
            payload: payload, approvals: approvals, signerPolicy: policy)
        let withoutPolicy = try MusubiProviderBundleVerificationAttestationV1(
            payload: payload, approvals: approvals, signerPolicy: nil)

        let encoded = try JSONEncoder().encode(withoutPolicy)
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["payload", "approvals", "signer_policy"])
        XCTAssertTrue(object["signer_policy"] is NSNull)
        XCTAssertEqual(
            try JSONDecoder().decode(MusubiProviderBundleVerificationAttestationV1.self, from: encoded),
            withoutPolicy
        )
        XCTAssertEqual(
            try JSONDecoder().decode(
                MusubiProviderBundleVerificationAttestationV1.self,
                from: JSONEncoder().encode(withPolicy)
            ),
            withPolicy
        )
        object.removeValue(forKey: "signer_policy")
        XCTAssertThrowsError(try JSONDecoder().decode(
            MusubiProviderBundleVerificationAttestationV1.self,
            from: JSONSerialization.data(withJSONObject: object)
        ))

        // The option is the record's last field: `None` is tag 0, `Some` is tag 1 and the sized
        // policy.
        let bare = try musubiProviderAttestationBareV1(withoutPolicy)
        let carried = try musubiProviderAttestationBareV1(withPolicy)
        var none = NoritoLayoutWriter(layout: .compact)
        none.writeField(Data([0]))
        var option = NoritoLayoutWriter(layout: .compact)
        option.writeUInt8(1)
        option.writeField(try musubiSignerPolicyBareV1(policy))
        var some = NoritoLayoutWriter(layout: .compact)
        some.writeField(option.data)
        XCTAssertTrue(bare.hasSuffix(none.data))
        XCTAssertEqual(carried, bare.dropLast(none.data.count) + some.data)
        XCTAssertNotEqual(
            try musubiProviderBundleAttestationDigestV1(withPolicy),
            try musubiProviderBundleAttestationDigestV1(withoutPolicy)
        )
    }

    /// The seed-ingress receipt keeps `signer_policy` in its exact JSON key set (`null` for the
    /// fixture's single-key broker) and writes it back. The key is added when the fixture predates
    /// the step-3 regeneration.
    func testSeedIngressReceiptJSONCarriesTheSignerPolicy() throws {
        var receipt = try fixtureStagingReceipt()
        receipt["signer_policy"] = NSNull()
        let decoded = try JSONDecoder().decode(
            MusubiSeedIngressReceiptV1.self, from: JSONSerialization.data(withJSONObject: receipt))
        XCTAssertNil(decoded.signerPolicy)
        let written = try XCTUnwrap(
            JSONSerialization.jsonObject(with: JSONEncoder().encode(decoded)) as? [String: Any])
        XCTAssertEqual(Set(written.keys), ["payload", "approvals", "signer_policy"])
        XCTAssertTrue(written["signer_policy"] is NSNull)

        let policy = try MusubiSignerPolicyV1(threshold: 2, members: canonicalMembers().map(\.1))
        let carried = try MusubiSeedIngressReceiptV1(
            payload: decoded.payload, approvals: decoded.approvals, signerPolicy: policy)
        let carriedJSON = try JSONEncoder().encode(carried)
        XCTAssertEqual(
            try JSONDecoder().decode(MusubiSeedIngressReceiptV1.self, from: carriedJSON).signerPolicy,
            policy
        )
        let carriedObject = try XCTUnwrap(JSONSerialization.jsonObject(with: carriedJSON) as? [String: Any])
        XCTAssertEqual(
            try JSONDecoder().decode(
                MusubiSignerPolicyV1.self,
                from: JSONSerialization.data(withJSONObject: XCTUnwrap(carriedObject["signer_policy"]))
            ),
            policy
        )

        receipt.removeValue(forKey: "signer_policy")
        XCTAssertThrowsError(try JSONDecoder().decode(
            MusubiSeedIngressReceiptV1.self, from: JSONSerialization.data(withJSONObject: receipt)))
    }

    private func fixtureStagingReceipt() throws -> [String: Any] {
        var current = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        var fixture: URL?
        for _ in 0..<8 where fixture == nil {
            let candidate = current.appendingPathComponent("fixtures/musubi/sdk_v1.json")
            if FileManager.default.fileExists(atPath: candidate.path) { fixture = candidate }
            current.deleteLastPathComponent()
        }
        let root = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: XCTUnwrap(fixture))) as? [String: Any])
        let routes = try XCTUnwrap(root["routes"] as? [[String: Any]])
        let route = try XCTUnwrap(routes.first { ($0["path"] as? String) == MusubiToriiClientV1.archiveLocationsPath })
        let response = try XCTUnwrap(route["response"] as? [String: Any])
        let archive = try XCTUnwrap(response["archive"] as? [String: Any])
        return try XCTUnwrap(archive["staging_receipt"] as? [String: Any])
    }

    private func binding(_ completionSigner: String) throws -> MusubiProviderBundleVerificationBindingV1 {
        let ownerKey = try XCTUnwrap(Data(hexString:
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"))
        let owner = try AccountAddress.fromAccount(publicKey: ownerKey, algorithm: "ed25519")
            .toI105(networkPrefix: 753)
        let authority = try MusubiProviderIngestCompletionAuthorityV1(
            providerOwner: owner,
            completionSigner: completionSigner,
            signerPolicy: MusubiProviderIngestCompletionSignerPolicyV1(
                policyID: [UInt8](repeating: 1, count: 32), revision: 1,
                predecessorDigest: nil, policyDigest: [UInt8](repeating: 2, count: 32)
            )
        )
        let digest = try MusubiDigest32V1(bytes: [UInt8](repeating: 3, count: 32))
        return try MusubiProviderBundleVerificationBindingV1(
            networkId: NetworkId(bytes: Data(repeating: 7, count: 32)),
            providerID: digest, completedBy: completionSigner, completionAuthority: authority,
            replicationOrder: digest, assignmentRevision: 1, completionEpoch: 1,
            finalizedAnchor: MusubiProviderIngestFinalizedAnchorV1(
                height: 1, blockHash: [UInt8](repeating: 5, count: 32)),
            archiveID: digest, bundleDigest: digest, descriptorDigest: digest,
            semanticReleaseManifestDigest: digest, verificationLockDigest: digest, sourceTreeDigest: digest
        )
    }
}

private extension Data {
    func hasSuffix(_ suffix: Data) -> Bool {
        count >= suffix.count && self.suffix(suffix.count) == suffix
    }
}
