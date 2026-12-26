// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import Foundation
@testable import IrohaSwift
import XCTest

/// Rust-authored canonical validator and staking DTO bytes consumed by Swift.
final class ValidatorStakingNoritoV1FixtureTests: XCTestCase {
    private let expectedKinds: Set<String> = [
        "validator_generation", "epoch_authorization", "dkg_session", "dkg_transcript",
        "committee_transition", "monetary_plan", "monetary_bond_plan", "monetary_unbond_plan",
        "monetary_slash_plan", "fee_reward_claim_plan", "rebind_peer",
        "pq_validator_generation", "pq_epoch_authorization", "pq_retention_authorization",
        "voting_upgrade_authorization",
    ]

    func testCanonicalRustFixtures() throws {
        let rows = try fixtureRows()
        XCTAssertEqual(Set(rows.keys), expectedKinds)

        let authority = try ValidatorStakingNoritoV1.ValidatorGeneration(
            noritoPayload: rows["validator_generation"]!
        )
        XCTAssertEqual(authority.generation, 0)
        XCTAssertEqual(authority.validators.count, 4)
        XCTAssertTrue(authority.validators.allSatisfy { $0.algorithm == .blsNormal })
        XCTAssertEqual(authority.noritoPayload, rows["validator_generation"])

        let epoch = try ValidatorStakingNoritoV1.EpochAuthorization(
            noritoPayload: rows["epoch_authorization"]!
        )
        XCTAssertEqual(epoch.decision, .genesis)
        XCTAssertEqual(epoch.authorityGeneration, 0)
        XCTAssertEqual(epoch.noritoPayload, rows["epoch_authorization"])

        let session = try ValidatorStakingNoritoV1.DkgSession(
            noritoPayload: rows["dkg_session"]!
        )
        XCTAssertEqual(session.committeeSize, 4)
        XCTAssertEqual(session.threshold, 2)
        XCTAssertEqual(session.authorityGeneration, 1)
        XCTAssertEqual(session.noritoPayload, rows["dkg_session"])

        let transcript = try ValidatorStakingNoritoV1.DkgTranscript(
            noritoPayload: rows["dkg_transcript"]!
        )
        XCTAssertEqual(transcript.recipientKeys.count, 4)
        XCTAssertEqual(transcript.dealerCommitments.count, 4)
        XCTAssertEqual(transcript.encryptedShares.count, 16)
        XCTAssertEqual(transcript.shareAcceptances.count, 16)
        XCTAssertEqual(transcript.finalizedAtHeight, 131)
        XCTAssertEqual(transcript.noritoPayload, rows["dkg_transcript"])

        let transition = try ValidatorStakingNoritoV1.CommitteeTransition(
            noritoPayload: rows["committee_transition"]!
        )
        XCTAssertEqual(transition.preparation.targetEpoch, 2)
        XCTAssertEqual(transition.preparation.committee.count, 4)
        let policy = transition.preparation.eligibility
        XCTAssertEqual(policy.assetScope, .global)
        XCTAssertEqual(policy.assetScale, 9)
        XCTAssertEqual(policy.epochLengthBlocks, 100)
        XCTAssertFalse(policy.minSelfBond.mantissaLittleEndian.isEmpty)
        XCTAssertFalse(policy.minNominationBond.mantissaLittleEndian.isEmpty)
        XCTAssertTrue((4...31).contains(policy.maxValidators))
        XCTAssertEqual(try ValidatorStakingNoritoV1.ElectionPolicy(noritoPayload: policy.noritoPayload).noritoPayload,
                       policy.noritoPayload)
        for member in transition.preparation.committee {
            XCTAssertEqual(member.publicKey.count, 48)
            XCTAssertEqual(member.proofOfPossession.count, 96)
            XCTAssertEqual(try ValidatorStakingNoritoV1.CommitteeMember(noritoPayload: member.noritoPayload).noritoPayload,
                           member.noritoPayload)
        }
        XCTAssertTrue(transition.pqReadiness.isEmpty)
        guard case let .installed(binding) = try XCTUnwrap(transition.outcome).beacon else {
            return XCTFail("expected installed threshold transcript")
        }
        XCTAssertEqual(binding.noritoPayload, transition.credentials?.beacon.noritoPayload)
        XCTAssertEqual(transition.credentials?.beacon.sessionID, Data(repeating: 0x31, count: 32))
        XCTAssertEqual(transition.outcome?.decision, .activate)
        XCTAssertEqual(transition.noritoPayload, rows["committee_transition"])
        var retired = try fields(transition.noritoPayload)
        XCTAssertEqual(retired.count, 5)
        XCTAssertEqual(retired.remove(at: 3), vector([]))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeTransition(noritoPayload: record(retired)))

        let plan = try ValidatorStakingNoritoV1.MonetaryPlan(
            noritoPayload: rows["monetary_plan"]!
        )
        XCTAssertNotNil(plan.networkScope)
        XCTAssertEqual(plan.amount.mantissaLittleEndian, Data([0xE8, 0x03]))
        XCTAssertEqual(plan.precondition.kind, .registration)
        XCTAssertEqual(plan.precondition.activationHeight, 201)
        XCTAssertEqual(plan.sourceAsset.definition, plan.destinationAsset.definition)
        XCTAssertEqual(plan.noritoPayload, rows["monetary_plan"])

        let claim = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: rows["fee_reward_claim_plan"]!)
        XCTAssertNotNil(claim.networkScope)
        XCTAssertEqual(claim.validUntilHeight, 210)
        XCTAssertEqual(claim.noritoPayload, rows["fee_reward_claim_plan"])
        let fee = claim.feeClaim
        XCTAssertEqual(fee.lifecycleSeal, Data(repeating: 0x77, count: 32))
        XCTAssertEqual(fee.beneficiaryID, plan.sourceAsset.account)
        XCTAssertEqual(fee.beneficiaryRevision, 4)
        XCTAssertEqual(fee.sourceAsset.noritoPayload, plan.destinationAsset.noritoPayload)
        XCTAssertEqual(fee.destinationAsset.noritoPayload, plan.sourceAsset.noritoPayload)
        XCTAssertEqual(fee.amount.mantissaLittleEndian, Data([7]))
        XCTAssertEqual(fee.expectedClaimSequence, 5)
        XCTAssertEqual(try ValidatorStakingNoritoV1.FeeRewardClaim(noritoPayload: fee.noritoPayload).noritoPayload,
                       fee.noritoPayload)

        let rebind = try ValidatorStakingNoritoV1.RebindPeer(
            noritoPayload: rows["rebind_peer"]!
        )
        XCTAssertEqual(rebind.laneID, 0)
        XCTAssertEqual(rebind.noritoPayload, rows["rebind_peer"])
    }

    func testPqGenerationAndVotingUpgradeMatchRustBytes() throws {
        let rows = try fixtureRows()
        let generation = try XCTUnwrap(rows["pq_validator_generation"], "regenerate norito_v1.tsv")
        let authority = try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: generation)
        XCTAssertEqual(authority.validators.count, 4)
        XCTAssertTrue(authority.validators.allSatisfy { $0.algorithm == .mlDsa })
        XCTAssertEqual(authority.noritoPayload, generation)

        let pqGenesis = try XCTUnwrap(rows["pq_epoch_authorization"], "regenerate norito_v1.tsv")
        let genesis = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: pqGenesis)
        XCTAssertEqual(genesis.version, 1)
        XCTAssertEqual(genesis.decision, .genesis)
        guard case .pqV1 = genesis.beacon else { return XCTFail("expected PQ beacon") }
        XCTAssertEqual(genesis.noritoPayload, pqGenesis)

        let pqRetention = try XCTUnwrap(rows["pq_retention_authorization"], "regenerate norito_v1.tsv")
        let retention = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: pqRetention)
        XCTAssertEqual(retention.version, 1)
        XCTAssertEqual(retention.epoch, 1)
        XCTAssertEqual(retention.decision, .retain)
        guard case .pqV1 = retention.beacon else { return XCTFail("expected PQ beacon") }
        XCTAssertEqual(retention.noritoPayload, pqRetention)

        let original = try XCTUnwrap(rows["voting_upgrade_authorization"], "regenerate norito_v1.tsv")
        let upgrade = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: original)
        XCTAssertEqual(upgrade.version, 2)
        XCTAssertEqual(upgrade.epoch, 3)
        XCTAssertEqual(upgrade.decision, .activate)
        guard case .installed = upgrade.beacon else { return XCTFail("expected installed beacon") }
        XCTAssertEqual(upgrade.noritoPayload, original)
        let authorization = try fields(original)
        let changes: [(Int, Data)] = [
            (0, uint(3, bytes: 2)), (2, uint(2)), (7, uint(2, bytes: 4)), (10, uint(3, bytes: 4)),
        ]
        for (index, value) in changes {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.EpochAuthorization(
                noritoPayload: replacing(authorization, index: index, value: value)))
        }
    }

    func testEveryRowThatRustRefusesIsRefused() throws {
        let refused = try fixtureLines().filter { $0.key.hasPrefix("refused_") }
        let decoders: [String: (Data) throws -> Void] = [
            "refused_validator_generation_": { _ = try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: $0) },
            "refused_epoch_authorization_": { _ = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: $0) },
        ]
        for prefix in decoders.keys {
            XCTAssertTrue(refused.keys.contains { $0.hasPrefix(prefix) }, "missing \(prefix) rows")
        }
        for (name, bytes) in refused {
            let decode = try XCTUnwrap(decoders.first { name.hasPrefix($0.key) }?.value, name)
            XCTAssertThrowsError(try decode(bytes), "\(name) was accepted")
        }
    }

    /// One change per clause of Rust `ValidatorEpochAuthorizationV1::validate`, refused for its reason.
    func testEpochAuthorizationsThatRustRefusesDoNotDecode() throws {
        typealias Authorization = ValidatorStakingNoritoV1.EpochAuthorization
        let rows = try fixtureRows()
        let absent = Data(repeating: 0, count: 32)
        let named = Data(repeating: 7, count: 32)
        let interval = "invalid epoch authorization"
        let beacon = "incompatible beacon decision"
        let authority = "epoch authorization names no authority"
        let identity = "epoch authorization contradicts its decision"
        func installed(_ session: Data, _ transcript: Data) -> Data {
            uint(1, bytes: 4) + record([record([session, transcript])])
        }
        func assertRefused(_ name: String, _ fields: [Data], _ changes: [(Int, Data, String)], line: UInt = #line) {
            for (index, value, reason) in changes {
                let bytes = replacing(fields, index: index, value: value)
                XCTAssertThrowsError(try Authorization(noritoPayload: bytes), "\(name) field \(index)", line: line) { error in
                    guard case CanonicalNoritoDecodingError.invalidField(let actual) = error else {
                        return XCTFail("\(name) field \(index): unexpected \(error)", line: line)
                    }
                    XCTAssertEqual(actual, reason, "\(name) field \(index)", line: line)
                }
            }
        }

        for name in ["epoch_authorization", "pq_epoch_authorization"] {
            assertRefused(name, try fields(XCTUnwrap(rows[name])), [
                (2, uint(1), identity), (3, uint(2), identity), (5, uint(1), identity), (6, absent, authority),
                (7, installed(named, named), beacon), (8, named, identity), (9, named, identity),
            ])
        }

        var activation = try fields(XCTUnwrap(rows["voting_upgrade_authorization"]))
        activation[0] = uint(1, bytes: 2)
        XCTAssertNoThrow(try Authorization(noritoPayload: record(activation)))
        XCTAssertNoThrow(try Authorization(
            noritoPayload: replacing(activation, index: 7, value: installed(named, named))))
        assertRefused("activation", activation, [
            (2, uint(0), identity), (3, uint(0), interval), (3, uint(1), identity), (4, uint(300), interval),
            (6, absent, authority), (7, uint(0, bytes: 4), beacon),
            (7, installed(absent, named), beacon), (7, installed(named, absent), beacon),
            (8, absent, identity), (9, absent, identity), (10, uint(2, bytes: 4), identity),
        ])

        var retention = activation
        retention[9] = absent
        retention[10] = uint(2, bytes: 4)
        XCTAssertEqual(try Authorization(noritoPayload: record(retention)).decision, .retain)
        assertRefused("retention", retention, [(9, named, identity), (10, uint(3, bytes: 4), identity)])
    }

    func testValidatorGenerationRequiresAnExactOrderedSingleSuiteRoster() throws {
        let rows = try fixtureRows()
        let generation = try fields(XCTUnwrap(rows["validator_generation"]))
        let validators = try vectorFields(generation[2])
        let foreignPeer = try fields(XCTUnwrap(rows["rebind_peer"]))[2]
        let invalid: [Data] = [
            record(Array(generation.dropLast())),
            record([uint(1, bytes: 2)] + generation),
            replacing(generation, index: 0, value: Data(repeating: 0, count: 32)),
            replacing(generation, index: 2, value: vector(Array(validators.reversed()))),
            replacing(generation, index: 2, value: vector(Array(repeating: validators[0], count: 4))),
            replacing(generation, index: 2, value: vector(Array(validators.prefix(3)))),
            replacing(generation, index: 2, value: vector(validators + [validators[0]])),
            replacing(generation, index: 2, value: vector([foreignPeer] + Array(validators.dropFirst()))),
            replacing(generation, index: 2, value: vector(validators.map {
                record([$0, Data(repeating: 1, count: 32), Data(repeating: 2, count: 32)])
            })),
        ]
        for bytes in invalid {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: bytes))
        }
        let payload = replacing(generation, index: 1, value: uint(UInt64.max))
        let decoded = try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: payload)
        XCTAssertEqual(decoded.generation, UInt64.max)
        XCTAssertEqual(decoded.validators.map(\.noritoPayload), validators)
        XCTAssertEqual(decoded.noritoPayload, payload)
    }

    func testCommitteeCredentialsAndReadinessCarryOnlyBeaconCustody() throws {
        let transition = try ValidatorStakingNoritoV1.CommitteeTransition(
            noritoPayload: XCTUnwrap(fixtureRows()["committee_transition"]))
        let credentials = try XCTUnwrap(transition.credentials)
        XCTAssertEqual(try fields(credentials.noritoPayload).count, 1)
        XCTAssertEqual(credentials.beacon.noritoPayload, try fields(credentials.noritoPayload)[0])
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeCredentials(
            noritoPayload: record([Data(), credentials.beacon.noritoPayload])))

        // This DTO retains the proof payload; native beacon verification authenticates it.
        let proof = Data([0x42, 0x43])
        let payload = record([uint(3, bytes: 4), proof])
        let readiness = try ValidatorStakingNoritoV1.SeatReadiness(noritoPayload: payload)
        XCTAssertEqual(readiness.validatorIndex, 3)
        XCTAssertEqual(readiness.beaconPossession, proof)
        XCTAssertEqual(readiness.noritoPayload, payload)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.SeatReadiness(
            noritoPayload: record([uint(3, bytes: 4), Data(), proof])))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.SeatReadiness(
            noritoPayload: record([uint(3, bytes: 4)])))
    }

    func testMonetaryOperationFixturesBindExactTypedFieldsAndNetworkXor() throws {
        let rows = try fixtureRows()
        let registration = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: rows["monetary_plan"]!)
        let transition = try ValidatorStakingNoritoV1.CommitteeTransition(noritoPayload: rows["committee_transition"]!)
        let bond = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: rows["monetary_bond_plan"]!)
        let unbond = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: rows["monetary_unbond_plan"]!)
        let slash = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: rows["monetary_slash_plan"]!)
        guard case let .bond(bondBinding) = bond.precondition,
              case let .unbond(unbondBinding) = unbond.precondition,
              case let .slash(slashBinding) = slash.precondition else {
            XCTFail("operation-specific fixtures must decode to their exact typed variants")
            return
        }
        XCTAssertEqual(bondBinding.peerID.algorithm, .blsNormal)
        XCTAssertEqual(bondBinding.peerID.noritoPayload, transition.preparation.committee[0].validator)
        XCTAssertEqual(bondBinding.peerID.publicKey, transition.preparation.committee[0].publicKey)
        XCTAssertEqual(unbondBinding.requestHash, Data(repeating: 0x75, count: 32))
        XCTAssertEqual(slashBinding.slashableExposure.mantissaLittleEndian, Data([0xdc, 0x05]))
        XCTAssertEqual(slashBinding.slashableExposure.scale, 0)
        for (name, plan) in [("monetary_bond_plan", bond), ("monetary_unbond_plan", unbond), ("monetary_slash_plan", slash)] {
            XCTAssertEqual(plan.networkScope, transition.preparation.networkID)
            XCTAssertEqual(plan.validUntilHeight, 210)
            XCTAssertEqual(plan.amount.mantissaLittleEndian, registration.amount.mantissaLittleEndian)
            XCTAssertEqual(plan.amount.scale, 0)
            XCTAssertEqual(plan.precondition.activationHeight, 201)
            for asset in [plan.sourceAsset, plan.destinationAsset] {
                XCTAssertEqual(asset.definition, transition.preparation.eligibility.xorAssetDefinitionID)
                XCTAssertNil(asset.scopeDataspace)
            }
            let deposits = plan.precondition.kind == .bond
            XCTAssertEqual(plan.sourceAsset.noritoPayload, deposits ? registration.sourceAsset.noritoPayload : registration.destinationAsset.noritoPayload)
            XCTAssertEqual(plan.destinationAsset.noritoPayload, deposits ? registration.destinationAsset.noritoPayload : registration.sourceAsset.noritoPayload)
            XCTAssertEqual(plan.noritoPayload, rows[name])
        }
    }

    func testAssetScopeRequiresCanonicalDataSpaceId() throws {
        let plan = try fields(fixtureRows()["monetary_plan"]!)
        let source = try fields(plan[2])
        let destination = try fields(plan[3])
        let tag = uint(1, bytes: 4)
        for id in [UInt64(0), 42, UInt64.max] {
            let scope = tag + record([record([uint(id)])])
            if id == 42 {
                // Rust asset_balance_scope_dataspace_encoding_shape.
                XCTAssertEqual(scope, Data([1, 0, 0, 0, 9, 8, 42, 0, 0, 0, 0, 0, 0, 0]))
            }
            let payload = replacing(source, index: 2, value: scope)
            let asset = try ValidatorStakingNoritoV1.AssetID(noritoPayload: payload)
            XCTAssertEqual(asset.scopeDataspace, id)
            XCTAssertEqual(asset.noritoPayload, payload)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: replacing(plan, index: 2, value: payload)))
            var bothScoped = plan
            bothScoped[2] = payload
            bothScoped[3] = replacing(destination, index: 2, value: scope)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: record(bothScoped)))
        }
        for body in [uint(42), record([uint(42, bytes: 7)]), record([uint(42) + Data([0])]),
                     record([uint(42), Data()])] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.AssetID(
                noritoPayload: replacing(source, index: 2, value: tag + record([body]))))
        }
    }

    func testAssetRejectsNoncanonicalAccountController() throws {
        let plan = try fields(fixtureRows()["monetary_plan"]!)
        let source = try fields(plan[2])
        let invalidKey = uint(0, bytes: 4) + record([vector([Data([0xff])])])
        for account in [Data(), uint(127, bytes: 4), invalidKey, source[0] + Data([0])] {
            let payload = replacing(source, index: 0, value: account)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.AssetID(noritoPayload: payload))
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: replacing(plan, index: 2, value: payload)))
        }
    }

    func testRebindAndBeaconRecordsRejectMalformedIdentitiesAndSignatures() throws {
        let rows = try fixtureRows()
        let rebind = try fields(rows["rebind_peer"]!)
        let badSignatures = [uint(0), uint(UInt64.max), rebind[3] + Data([0]),
                             vector(Array(repeating: Data([0]), count: 64)),
                             uint(1) + record([Data([1, 2])])]
        for signature in badSignatures {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.RebindPeer(
                noritoPayload: replacing(rebind, index: 3, value: signature)))
        }
        for index in [1, 2] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.RebindPeer(
                noritoPayload: replacing(rebind, index: index, value: rebind[index] + Data([0]))))
        }
        let transcript = try fields(rows["dkg_transcript"]!)
        for index in 3...6 {
            var records = try vectorFields(transcript[index])
            let signed = try fields(records[0])
            // The rebind fixture contains a valid Ed25519 envelope. DKG requires BLS-normal.
            for signature in [rebind[3], vector(Array(repeating: Data([0]), count: 96))] {
                records[0] = replacing(signed, index: signed.count - 1, value: signature)
                XCTAssertThrowsError(try ValidatorStakingNoritoV1.DkgTranscript(
                    noritoPayload: replacing(transcript, index: index, value: vector(records))))
            }
        }
        let recipient = try fields(vectorFields(transcript[4])[0])
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.DkgRecipientKey(
            noritoPayload: replacing(recipient, index: 1, value: rebind[2])))
    }

    func testMonetaryBindingsRejectMalformedPeerHashAndExposure() throws {
        let rows = try fixtureRows()
        func assertRejected(_ kind: String, _ tag: UInt64, _ body: [Data], file: StaticString = #filePath, line: UInt = #line) throws {
            let original = try fields(rows[kind]!)
            let variant = uint(tag, bytes: 4) + record([record(body)])
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPrecondition(noritoPayload: variant), file: file, line: line)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: replacing(original, index: 5, value: variant)), file: file, line: line)
        }
        let peer = try fields(fields(fields(rows["monetary_bond_plan"]!)[5].dropFirst(4))[0])[1]
        let key = try vectorFields(fields(peer)[0])
        let badPeers = [
            Data(), record([]), record([Data()]), record([vector([])]),
            record([vector([Data([0xff])] + Array(key.dropFirst()))]),
            record([vector(Array(key.dropLast()))]),
            record([vector(key + [Data([1])])]),
            record([vector([Data([2])] + Array(repeating: Data([0]), count: 48))]),
            record([vector([Data([2, 0])] + Array(key.dropFirst()))]),
            record([vector(key), Data([0])]),
        ]
        for malformed in badPeers { try assertRejected("monetary_bond_plan", 1, [uint(201), malformed]) }
        for width in [0, 1, 31, 33] {
            try assertRejected("monetary_unbond_plan", 2, [uint(201), Data(repeating: 0x75, count: width)])
        }
        var unmarked = Data(repeating: 0x75, count: 32)
        unmarked[31] = 0x74
        try assertRejected("monetary_unbond_plan", 2, [uint(201), unmarked])
        for malformed in [quantity([0xff], scale: 0), quantity([10], scale: 1), quantity([1], scale: 29), Data()] {
            try assertRejected("monetary_slash_plan", 3, [uint(201), malformed])
        }
        for (kind, tag, binding) in [("monetary_bond_plan", UInt64(1), peer),
                                   ("monetary_unbond_plan", 2, Data(repeating: 0x75, count: 32)),
                                   ("monetary_slash_plan", 3, quantity([0xdc, 5], scale: 0))] {
            try assertRejected(kind, tag, [uint(201)])
            try assertRejected(kind, tag, [uint(201), binding, Data([0])])
            for width in [0, 7, 9] { try assertRejected(kind, tag, [Data(repeating: 0, count: width), binding]) }
            try assertRejected(kind, 4, [uint(201), binding])
            try assertRejected(kind, UInt64(UInt32.max), [uint(201), binding])
        }
        let body = record([uint(201), Data(repeating: 0x75, count: 32)])
        let nonminimal = uint(2, bytes: 4) + Data([UInt8(body.count) | 0x80, 0]) + body
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPrecondition(noritoPayload: nonminimal))
    }

    func testMonetaryPlanRequiresActiveTenureAndSufficientSlashableExposure() throws {
        let rows = try fixtureRows()
        for kind in ["monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan"] {
            let plan = try fields(rows[kind]!)
            let binding = try fields(fields(plan[5].dropFirst(4))[0])
            let zero = plan[5].prefix(4) + record([replacing(binding, index: 0, value: uint(0))])
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: replacing(plan, index: 5, value: zero)))
        }

        let slash = try fields(rows["monetary_slash_plan"]!)
        func payload(_ amount: Data, _ exposure: Data) -> Data {
            var plan = slash
            plan[4] = amount
            plan[5] = uint(3, bytes: 4) + record([record([uint(201), exposure])])
            return record(plan)
        }
        let one = quantity([1], scale: 0)
        let justOver = quantity([101], scale: 2)
        let wide = quantity(Array(repeating: 0, count: 50) + [1], scale: 0)
        let wider = quantity([1] + Array(repeating: 0, count: 49) + [1], scale: 0)
        for bytes in [payload(justOver, justOver), payload(justOver, quantity([2], scale: 0)),
                      payload(one, justOver), payload(wide, wide)] {
            XCTAssertEqual(try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: bytes).noritoPayload, bytes)
        }
        for bytes in [payload(one, quantity([], scale: 0)), payload(one, quantity([99], scale: 2)),
                      payload(justOver, one), payload(wider, wide)] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: bytes))
        }
    }

    func testMonetaryBindingsPreserveUnsignedHeightAndOwnedValues() throws {
        let rows = try fixtureRows()
        for (kind, tag) in [("monetary_bond_plan", UInt64(1)), ("monetary_unbond_plan", 2), ("monetary_slash_plan", 3)] {
            var plan = try fields(rows[kind]!)
            var binding = try fields(fields(plan[5].dropFirst(4))[0])
            for height in [UInt64(1), UInt64.max] {
                binding[0] = uint(height)
                plan[5] = uint(tag, bytes: 4) + record([record(binding)])
                var bytes = record(plan)
                let original = bytes
                let decoded = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: bytes)
                bytes.resetBytes(in: 0..<bytes.count)
                XCTAssertEqual(decoded.precondition.activationHeight, height)
                XCTAssertEqual(decoded.noritoPayload, original)
                switch decoded.precondition {
                case .bond(let value):
                    var key = value.peerID.publicKey
                    key.resetBytes(in: 0..<key.count)
                    XCTAssertNotEqual(value.peerID.publicKey, key)
                case .unbond(let value):
                    var hash = value.requestHash
                    hash.resetBytes(in: 0..<hash.count)
                    XCTAssertEqual(value.requestHash, Data(repeating: 0x75, count: 32))
                case .slash(let value): XCTAssertEqual(value.slashableExposure.mantissaLittleEndian, Data([0xdc, 5]))
                case .registration: XCTFail("wrong monetary variant")
                }
            }
        }
        // PeerId is a generic Rust key identity, not a BLS-only wire alias.
        let replacementPeer = try fields(rows["rebind_peer"]!)[2]
        let peer = try ValidatorStakingNoritoV1.PeerID(noritoPayload: replacementPeer)
        XCTAssertEqual(peer.algorithm, .ed25519)
        XCTAssertEqual(peer.noritoPayload, replacementPeer)
    }

    func testTruncatedRecordsFailClosed() throws {
        let rows = try fixtureRows()
        let decoders: [String: (Data) throws -> Void] = [
            "validator_generation": { _ = try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: $0) },
            "epoch_authorization": { _ = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: $0) },
            "dkg_session": { _ = try ValidatorStakingNoritoV1.DkgSession(noritoPayload: $0) },
            "dkg_transcript": { _ = try ValidatorStakingNoritoV1.DkgTranscript(noritoPayload: $0) },
            "committee_transition": { _ = try ValidatorStakingNoritoV1.CommitteeTransition(noritoPayload: $0) },
            "monetary_plan": { _ = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: $0) },
            "monetary_bond_plan": { _ = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: $0) },
            "monetary_unbond_plan": { _ = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: $0) },
            "monetary_slash_plan": { _ = try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: $0) },
            "fee_reward_claim_plan": { _ = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: $0) },
            "rebind_peer": { _ = try ValidatorStakingNoritoV1.RebindPeer(noritoPayload: $0) },
            "pq_validator_generation": { _ = try ValidatorStakingNoritoV1.ValidatorGeneration(noritoPayload: $0) },
            "pq_epoch_authorization": { _ = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: $0) },
            "pq_retention_authorization": { _ = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: $0) },
            "voting_upgrade_authorization": { _ = try ValidatorStakingNoritoV1.EpochAuthorization(noritoPayload: $0) },
        ]
        for (kind, bytes) in rows {
            XCTAssertThrowsError(try decoders[kind]!(Data(bytes.dropLast())), kind)
        }
    }

    func testQuantityRejectsNoncanonicalDecimals() throws {
        func quantity(_ mantissa: [UInt8], scale: UInt8) -> Data {
            let mantissaField = [UInt8(mantissa.count), 0, 0, 0] + mantissa
            let scaleField: [UInt8] = [scale, 0, 0, 0]
            return Data([UInt8(mantissaField.count)] + mantissaField + [4] + scaleField)
        }

        XCTAssertEqual(
            try ValidatorStakingNoritoV1.Quantity(noritoPayload: quantity([0xC8, 0], scale: 0)).mantissaLittleEndian,
            Data([0xC8, 0])
        )
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.Quantity(noritoPayload: quantity([10], scale: 1)))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.Quantity(noritoPayload: quantity([], scale: 1)))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.Quantity(noritoPayload: quantity([1], scale: 29)))
    }

    func testElectionPolicyRejectsSyntheticScopedImpreciseAndUnboundedStake() throws {
        let policy = try fields(preparationFields()[11])
        let synthetic: [UInt8] = [
            0x5e, 0xcd, 0x1e, 0x80, 0xac, 0x7d, 0x4d, 0x18,
            0xb2, 0x27, 0x72, 0x09, 0x1a, 0x73, 0xfc, 0x13,
        ]
        let invalid: [(Int, Data)] = [
            (0, record(synthetic.map { Data([$0]) })),
            (0, record(Array(repeating: Data([0]), count: 16))),
            (1, uint(1, bytes: 4) + record([uint(7)])),
            (1, uint(0, bytes: 4) + Data([0])),
            (2, uint(8, bytes: 4)), (2, uint(10, bytes: 4)),
            (3, quantity([], scale: 0)), (4, quantity([], scale: 0)),
            (3, quantity([1], scale: 10)), (4, quantity([1], scale: 10)),
            (5, uint(3, bytes: 4)), (5, uint(5, bytes: 4)), (5, uint(34, bytes: 4)),
            (6, uint(0)), (6, uint(2)),
        ]
        for (index, value) in invalid {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.ElectionPolicy(
                noritoPayload: replacing(policy, index: index, value: value)), "policy field \(index)")
        }
        for maximum in [UInt32(4), 7, 31] {
            XCTAssertEqual(try ValidatorStakingNoritoV1.ElectionPolicy(
                noritoPayload: replacing(policy, index: 5, value: uint(UInt64(maximum), bytes: 4))).maxValidators,
                maximum)
        }
        XCTAssertEqual(try ValidatorStakingNoritoV1.ElectionPolicy(
            noritoPayload: replacing(policy, index: 6, value: uint(UInt64.max))).epochLengthBlocks, UInt64.max)
        for index in [3, 4] {
            let exact = try ValidatorStakingNoritoV1.ElectionPolicy(
                noritoPayload: replacing(policy, index: index, value: quantity([1], scale: 9)))
            XCTAssertEqual(index == 3 ? exact.minSelfBond.scale : exact.minNominationBond.scale, 9)
        }
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.ElectionPolicy(noritoPayload: record(Array(policy.dropLast()))))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.ElectionPolicy(noritoPayload: record(policy + [uint(1, bytes: 4)])))
    }

    func testPqReadinessAndBeaconAreSeparateFromInstalledThresholdCredentials() throws {
        // Synthetic widths and seat order exercise decoding only.
        let proof = uint(3_309) + Data(repeating: 5, count: 3_309)
        let members = (1...4).map { seat -> Data in
            let key = [Data([4])] + Array(repeating: Data([UInt8(seat)]), count: 1_952)
            return record([record([vector(key)]), proof])
        }
        var frozen = try preparationFields()
        frozen[12] = vector(members)
        var authorization = try fields(fixtureRows()["epoch_authorization"]!)
        authorization[2] = frozen[5]
        authorization[3] = frozen[6]
        authorization[4] = frozen[7]
        authorization[5] = frozen[8]
        authorization[7] = uint(2, bytes: 4)
        authorization[8] = frozen[9]
        authorization[9] = Data(repeating: 9, count: 32)
        authorization[10] = uint(1, bytes: 4)
        let seats = (0..<4).map { record([uint(UInt64($0), bytes: 4), proof]) }
        let transition = [record(frozen), Data([0]), vector([]), vector(seats), option(record(authorization))]
        let payload = record(transition)
        let decoded = try ValidatorStakingNoritoV1.CommitteeTransition(noritoPayload: payload)
        XCTAssertEqual(decoded.noritoPayload, payload)
        XCTAssertEqual(decoded.pqReadiness.map(\.validatorIndex), [0, 1, 2, 3])
        XCTAssertTrue(decoded.preparation.committee.allSatisfy { $0.algorithm == .mlDsa })
        guard case .pqV1 = try XCTUnwrap(decoded.outcome).beacon else {
            return XCTFail("expected PQ beacon")
        }

        var mixed = frozen
        mixed[12] = vector(Array(members.dropLast()) + [try vectorFields(preparationFields()[12])[0]])
        let credential = record([record([Data(repeating: 1, count: 32), Data(repeating: 2, count: 32)])])
        for invalid in [
            replacing(transition, index: 0, value: record(mixed)),
            replacing(transition, index: 1, value: option(credential)),
            replacing(transition, index: 2, value: vector([record([uint(0, bytes: 4), proof])])),
            replacing(transition, index: 3, value: vector(Array(seats.dropLast()))),
            replacing(transition, index: 3, value: vector(Array(seats.reversed()))),
            replacing(transition, index: 3, value: vector([seats[0], seats[0], seats[2], seats[3]])),
            replacing(transition, index: 4, value: option(replacing(authorization, index: 7, value: uint(0, bytes: 4)))),
            record(Array(transition.dropLast())),
        ] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeTransition(noritoPayload: invalid))
        }
        for tag in [uint(2, bytes: 4) + Data([0]), uint(3, bytes: 4)] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.EpochAuthorization(
                noritoPayload: replacing(authorization, index: 7, value: tag)))
        }
        for width in [3_308, 3_310] {
            let signature = uint(UInt64(width)) + Data(repeating: 1, count: width)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.PqSeatReadiness(
                noritoPayload: record([uint(1, bytes: 4), signature])))
        }
    }

    func testPreparationRejectsRetiredLayoutMalformedMembersAndOverflow() throws {
        let preparation = try preparationFields()
        let members = try vectorFields(preparation[12])
        let retiredRoster = try members.map { record([try fields($0)[0], uint(1)]) }
        let retiredPops = try members.map { try fields($0)[1] }
        var retired = preparation
        retired[11] = vector(retiredRoster)
        retired[12] = vector(retiredPops)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteePreparation(noritoPayload: record(retired)))
        var duplicated = members
        duplicated[1] = duplicated[0]
        let invalid: [(Int, Data)] = [
            (0, uint(2, bytes: 2)), (1, Data(repeating: 0, count: 32)), (3, uint(0)),
            (4, Data(repeating: 0, count: 32)), (5, uint(3)), (6, uint(101)),
            (7, uint(200)), (7, uint(301)), (8, uint(0)),
            (9, Data(repeating: 0, count: 32)), (10, Data(repeating: 0, count: 32)),
            (12, vector(Array(members.prefix(3)))), (12, vector(members + [members[0]])),
            (12, vector(Array(members.reversed()))), (12, vector(duplicated)),
            (12, vector(Array(repeating: members[0], count: 32))),
        ]
        for (index, value) in invalid {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteePreparation(
                noritoPayload: replacing(preparation, index: index, value: value)), "preparation field \(index)")
        }
        var overflow = preparation
        overflow[2] = uint(UInt64.max)
        overflow[5] = uint(1)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteePreparation(noritoPayload: record(overflow)))
        var heightOverflow = preparation
        heightOverflow[3] = uint(UInt64.max)
        heightOverflow[6] = uint(1)
        heightOverflow[7] = uint(100)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteePreparation(noritoPayload: record(heightOverflow)))

        let member = try fields(members[0])
        for length in [0, 95, 97] {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeMember(
                noritoPayload: replacing(member, index: 1, value: uint(UInt64(length)) + Data(repeating: 0, count: length))))
        }
        var key = try vectorFields(fields(member[0])[0])
        key[0] = Data([0])
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeMember(
            noritoPayload: replacing(member, index: 0, value: record([vector(key)]))))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.CommitteeMember(noritoPayload: record(Array(member.dropLast()))))
    }

    func testPreparationRetainsUnsignedHeightsAndValueData() throws {
        var high = try preparationFields()
        high[2] = uint(UInt64.max - 2)
        high[5] = uint(UInt64.max)
        high[3] = uint(UInt64.max - 109)
        high[6] = uint(UInt64.max - 100)
        high[7] = uint(UInt64.max - 1)
        var bytes = record(high)
        let original = bytes
        let decoded = try ValidatorStakingNoritoV1.CommitteePreparation(noritoPayload: bytes)
        XCTAssertEqual(decoded.targetEpoch, UInt64.max)
        XCTAssertEqual(decoded.lastHeight, UInt64.max - 1)
        bytes.resetBytes(in: 0..<bytes.count)
        var members = decoded.committee
        members.removeAll()
        var definition = decoded.eligibility.xorAssetDefinitionID
        definition.resetBytes(in: 0..<definition.count)
        XCTAssertEqual(decoded.committee.count, 4)
        XCTAssertEqual(decoded.noritoPayload, original)
    }

    private func preparationFields() throws -> [Data] {
        try fields(fields(fixtureRows()["committee_transition"]!)[0])
    }

    func testDkgBoundsAndUnsignedCutoffs() throws {
        let rows = try fixtureRows()
        var session = try fields(XCTUnwrap(rows["dkg_session"]))
        session[8] = uint(UInt64.max - 3)
        session[9] = uint(UInt64.max - 2)
        session[10] = uint(UInt64.max - 1)
        session[11] = uint(UInt64.max)
        XCTAssertEqual(try ValidatorStakingNoritoV1.DkgSession(noritoPayload: record(session)).acceptancesEndHeight, UInt64.max)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.DkgSession(noritoPayload: replacing(session, index: 8, value: uint(0))))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.DkgSession(noritoPayload: replacing(session, index: 11, value: uint(UInt64.max - 2))))
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.DkgSession(noritoPayload: replacing(session, index: 6, value: uint(34, bytes: 2))))
    }

    func testRewardPlanRequiresOneMandatoryFeeClaimAndExactLayout() throws {
        let plan = try fields(fixtureRows()["fee_reward_claim_plan"]!)
        let invalid: [Data] = [
            record(Array(plan.dropLast())), record(plan + [Data([0])]),
            replacing(plan, index: 2, value: Data([0])),
            replacing(plan, index: 2, value: option(plan[2])),
            replacing(plan, index: 1, value: uint(0)),
            replacing(plan, index: 0, value: uint(2, bytes: 4)),
            replacing(plan, index: 0, value: uint(0, bytes: 4) + Data([0])),
        ]
        for bytes in invalid {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: bytes))
        }
        var high = plan
        high[1] = uint(UInt64.max)
        let decoded = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: record(high))
        XCTAssertEqual(decoded.validUntilHeight, UInt64.max)
        XCTAssertEqual(decoded.feeClaim.noritoPayload, plan[2])
        XCTAssertEqual(decoded.noritoPayload, record(high))
    }

    func testStakingTransfersAndFeeClaimsRequireWholeXorMinorUnits() throws {
        let rows = try fixtureRows()
        let minor = quantity([1], scale: 9)
        let subMinor = quantity([1], scale: 10)
        XCTAssertEqual(try ValidatorStakingNoritoV1.Quantity(noritoPayload: subMinor).scale, 10)
        for name in ["monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan"] {
            let plan = try fields(rows[name]!)
            let valid = replacing(plan, index: 4, value: minor)
            XCTAssertEqual(try ValidatorStakingNoritoV1.MonetaryPlan(noritoPayload: valid).noritoPayload, valid)
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.MonetaryPlan(
                noritoPayload: replacing(plan, index: 4, value: subMinor)))
        }
        let reward = try fields(rows["fee_reward_claim_plan"]!)
        let fee = try fields(reward[2])
        let validFee = replacing(fee, index: 5, value: minor)
        let invalidFee = replacing(fee, index: 5, value: subMinor)
        let valid = replacing(reward, index: 2, value: validFee)
        XCTAssertEqual(try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: valid).noritoPayload, valid)
        XCTAssertThrowsError(try ValidatorStakingNoritoV1.RewardClaimPlan(
            noritoPayload: replacing(reward, index: 2, value: invalidFee)))
    }

    func testFeeRewardClaimRejectsChangedCustodyAndZeroAmount() throws {
        let bytes = try fixtureRows()["fee_reward_claim_plan"]!
        let decoded = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: bytes)
        let fee = decoded.feeClaim
        let claim = try fields(fee.noritoPayload)
        let source = try fields(claim[3])
        let destination = try fields(claim[4])
        let scope = uint(1, bytes: 4) + record([record([uint(7)])])
        let scopedSource = replacing(source, index: 2, value: scope)
        let scopedDestination = replacing(destination, index: 2, value: scope)
        var bothScoped = claim
        bothScoped[3] = scopedSource
        bothScoped[4] = scopedDestination
        let invalid: [Data] = [
            record(Array(claim.dropLast())), record(claim + [Data([0])]),
            replacing(claim, index: 0, value: Data(repeating: 0, count: 32)),
            replacing(claim, index: 0, value: Data(repeating: 0x77, count: 31)),
            replacing(claim, index: 0, value: Data(repeating: 0x77, count: 33)),
            replacing(claim, index: 0, value: record(Array(repeating: Data([0x77]), count: 32))),
            replacing(claim, index: 1, value: Data([1])),
            replacing(claim, index: 1, value: claim[1] + Data([0])),
            replacing(claim, index: 5, value: quantity([], scale: 0)),
            replacing(claim, index: 3, value: scopedSource),
            replacing(claim, index: 4, value: replacing(destination, index: 1,
                value: record(Array(repeating: Data([9]), count: 16)))),
            replacing(claim, index: 4, value: scopedDestination),
            record(bothScoped),
        ]
        for payload in invalid {
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.FeeRewardClaim(noritoPayload: payload))
            XCTAssertThrowsError(try ValidatorStakingNoritoV1.RewardClaimPlan(
                noritoPayload: replacing(fields(bytes), index: 2, value: payload)))
        }
        var high = claim
        high[2] = uint(UInt64.max)
        high[6] = uint(UInt64.max)
        let max = try ValidatorStakingNoritoV1.FeeRewardClaim(noritoPayload: record(high))
        XCTAssertEqual(max.beneficiaryRevision, UInt64.max)
        XCTAssertEqual(max.expectedClaimSequence, UInt64.max)
    }

    func testFeeRewardClaimRetainsExactSelfCustodyPayment() throws {
        let plan = try fields(fixtureRows()["fee_reward_claim_plan"]!)
        let original = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: record(plan))
        let claim = try fields(original.feeClaim.noritoPayload)
        let selfCustody = replacing(claim, index: 3, value: claim[4])
        let payload = replacing(plan, index: 2, value: selfCustody)
        let decoded = try ValidatorStakingNoritoV1.RewardClaimPlan(noritoPayload: payload)
        let fee = decoded.feeClaim
        XCTAssertEqual(fee.sourceAsset.noritoPayload, fee.destinationAsset.noritoPayload)
        XCTAssertEqual(fee.amount.mantissaLittleEndian, Data([7]))
        XCTAssertEqual(fee.noritoPayload, selfCustody)
        XCTAssertEqual(decoded.noritoPayload, payload)
    }

    private func option(_ value: Data) -> Data { Data([1]) + record([value]) }

    private func fields(_ payload: Data) throws -> [Data] {
        var reader = CanonicalNoritoReader(data: payload)
        var values = [Data]()
        while reader.remaining() > 0 {
            values.append(try reader.readCompactField())
        }
        return values
    }

    private func vectorFields(_ payload: Data) throws -> [Data] {
        var reader = CanonicalNoritoReader(data: payload)
        let count = Int(try reader.readUInt64LE())
        var values = [Data]()
        for _ in 0..<count {
            values.append(try reader.readCompactField())
        }
        XCTAssertEqual(reader.remaining(), 0)
        return values
    }

    private func record(_ fields: [Data]) -> Data {
        var output = Data()
        for field in fields {
            var length = UInt64(field.count)
            while length >= 0x80 {
                output.append(UInt8(length & 0x7f) | 0x80)
                length >>= 7
            }
            output.append(UInt8(length))
            output.append(field)
        }
        return output
    }

    private func replacing(_ fields: [Data], index: Int, value: Data) -> Data {
        var changed = fields
        changed[index] = value
        return record(changed)
    }

    private func vector(_ fields: [Data]) -> Data { uint(UInt64(fields.count)) + record(fields) }

    private func uint(_ value: UInt64, bytes: Int = 8) -> Data {
        Data((0..<bytes).map { UInt8(truncatingIfNeeded: value >> ($0 * 8)) })
    }

    private func quantity(_ mantissa: [UInt8], scale: UInt32) -> Data {
        record([uint(UInt64(mantissa.count), bytes: 4) + Data(mantissa), uint(UInt64(scale), bytes: 4)])
    }

    /// The rows that Rust accepts; rows named `refused_*` hold encodings that Rust refuses.
    private func fixtureRows() throws -> [String: Data] {
        try fixtureLines().filter { !$0.key.hasPrefix("refused_") }
    }

    private func fixtureLines() throws -> [String: Data] {
        var directory = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        while directory.path != "/" {
            let fixture = directory.appendingPathComponent("fixtures/validator_staking/norito_v1.tsv")
            if FileManager.default.fileExists(atPath: fixture.path) {
                var rows = [String: Data]()
                for line in try String(contentsOf: fixture, encoding: .utf8).split(separator: "\n") {
                    if line.isEmpty || line.hasPrefix("#") { continue }
                    let fields = line.split(separator: "\t", omittingEmptySubsequences: false)
                    guard fields.count == 2, rows[String(fields[0])] == nil,
                          expectedKinds.contains(String(fields[0])) || fields[0].hasPrefix("refused_"),
                          fields[1].count.isMultiple(of: 2) else {
                        throw FixtureError.invalidRow(String(line))
                    }
                    var bytes = Data()
                    let hex = Array(fields[1].utf8)
                    for index in stride(from: 0, to: hex.count, by: 2) {
                        guard let value = UInt8(String(decoding: hex[index..<(index + 2)], as: UTF8.self), radix: 16) else {
                            throw FixtureError.invalidRow(String(line))
                        }
                        bytes.append(value)
                    }
                    rows[String(fields[0])] = bytes
                }
                return rows
            }
            directory.deleteLastPathComponent()
        }
        throw FixtureError.missing
    }

    private enum FixtureError: Error {
        case missing
        case invalidRow(String)
    }
}
