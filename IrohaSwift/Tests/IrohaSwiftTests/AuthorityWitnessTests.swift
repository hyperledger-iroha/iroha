import Foundation
import XCTest
@testable import IrohaSwift

/// The Norito form of the authority witness against the vectors of
/// `specs/account_id_commitment.md` section 5.2, which Rust pins in
/// `iroha_data_model::account::witness::codec_tests`, and the signed-transaction field that
/// carries it.
final class AuthorityWitnessTests: XCTestCase {
    /// RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys.
    private static let rfc8032Test1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    private static let rfc8032Test2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
    private static let rfc8032Test3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"
    /// Vector V2's secp256k1 key (`fixtures/account/secp256k1_public_key.hex`).
    private static let v2Secp256k1 = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc"

    private func bytes(_ hex: String) throws -> Data { try XCTUnwrap(Data(hexString: hex)) }

    /// Vector V5: 2-of-3 Ed25519, members in canonical order.
    private func v5Witness() throws -> AuthorityWitness {
        .multisig(version: 1, threshold: 2, members: try [Self.rfc8032Test2, Self.rfc8032Test1, Self.rfc8032Test3].map {
            AuthorityWitness.Member(algorithm: .ed25519, publicKey: try bytes($0), weight: 1)
        })
    }

    func testMultisigFeeQuoteWitnessMatchesControllerJSON() throws {
        let witness = try v5Witness()
        let account = AccountAddress(idBytes: try XCTUnwrap(AccountIdCodec.id(of: witness)))
        let keys = [Self.rfc8032Test2, Self.rfc8032Test1, Self.rfc8032Test3].map { "ed0120" + $0.uppercased() }
        let expected = ToriiJSONValue.object([
            "kind": .string("Multisig"),
            "payload": .object([
                "version": .number(1),
                "threshold": .number(2),
                "members": .array(keys.map { .object(["public_key": .string($0), "weight": .number(1)]) })
            ])
        ])
        let policy = try MusubiSignerPolicyV1(threshold: 2, members: keys.map {
            try MusubiSignerPolicyMemberV1(publicKey: $0, weight: 1)
        })
        XCTAssertEqual(AuthorityWitness(policy: policy), witness)
        XCTAssertEqual(try witness.feeQuoteJSON(binding: account), expected)
        guard case let .multisig(_, _, members) = witness else { return XCTFail("expected a policy") }
        for malformed in [
            AuthorityWitness.multisig(version: 2, threshold: 2, members: members),
            .multisig(version: 1, threshold: 1, members: members),
            .multisig(version: 1, threshold: 2, members: Array(members.reversed()))
        ] {
            XCTAssertThrowsError(try malformed.feeQuoteJSON(binding: account))
        }
    }

    func testSingleKeyPayloadsArePinned() throws {
        // V1: tag 0, field(u32 Ed25519 = 0), field(u64 count 32 then the key): 50 bytes.
        let v1 = AuthorityWitness.single(algorithm: .ed25519, publicKey: try bytes(Self.rfc8032Test1))
        let v1Bytes = v1.encode()
        XCTAssertEqual(v1Bytes.hexEncodedString(), "00000000040000000028" + "2000000000000000" + Self.rfc8032Test1)
        XCTAssertEqual(v1Bytes.count, 50)
        XCTAssertEqual(try AuthorityWitness.decode(v1Bytes), v1)
        // V2: secp256k1 has wire tag 1 and a 33-byte key.
        let v2 = AuthorityWitness.single(algorithm: .secp256k1, publicKey: try bytes(Self.v2Secp256k1))
        XCTAssertEqual(v2.encode().hexEncodedString(), "00000000040100000029" + "2100000000000000" + Self.v2Secp256k1)
    }

    func testMultisigPayloadIsPinned() throws {
        // V5: tag 1, then the policy record. A member is field(u32 algorithm) 5 bytes,
        // field(key) 41 and field(u16 weight) 3.
        func member(_ key: String) -> String { "31" + "040000000028" + "2000000000000000" + key + "020100" }
        let sequence = "0300000000000000" + [Self.rfc8032Test2, Self.rfc8032Test1, Self.rfc8032Test3].map(member).joined()
        XCTAssertEqual(sequence.count / 2, 158)
        let record = "0101020200" + "9e01" + sequence
        XCTAssertEqual(record.count / 2, 165)
        let expected = "01000000" + "a501" + record
        XCTAssertEqual(try v5Witness().encode().hexEncodedString(), expected)
        XCTAssertEqual(try AuthorityWitness.decode(try bytes(expected)), try v5Witness())
    }

    func testEveryVariantAndAlgorithmRoundTripsWithoutKeyValidation() throws {
        // The decoder validates no key and no policy shape.
        var witnesses = SigningAlgorithm.allCases.sorted { $0.noritoDiscriminant < $1.noritoDiscriminant }
            .enumerated().map { index, algorithm in
                AuthorityWitness.single(algorithm: algorithm, publicKey: Data(repeating: UInt8(index), count: index * 7))
            }
        witnesses.append(try v5Witness())
        witnesses.append(.multisig(version: 1, threshold: 3, members: SigningAlgorithm.allCases.map {
            AuthorityWitness.Member(algorithm: $0, publicKey: Data(repeating: 0xA5, count: 3), weight: 1)
        }))
        witnesses.append(.multisig(version: 0, threshold: 0, members: []))
        for layout in [NoritoWireLayout.compact, .dense] {
            for witness in witnesses {
                let encoded = witness.encode(layout: layout)
                let decoded = try AuthorityWitness.decode(encoded, layout: layout)
                XCTAssertEqual(decoded, witness)
                XCTAssertEqual(decoded.encode(layout: layout), encoded)
            }
        }
    }

    func testDecodingChecksTheFramingAndTheAlgorithmTag() throws {
        // Thirty-one bytes are no Ed25519 key, and decoding does not care.
        let valid = AuthorityWitness.single(algorithm: .ed25519, publicKey: Data(repeating: 0x11, count: 31)).encode()
        XCTAssertNoThrow(try AuthorityWitness.decode(valid))
        // Every algorithm wire tag past the last one is refused (bytes 5..<9 are the tag).
        for tag: UInt32 in [13, 0x7F, 0xFF, 0x100, 0xFFFF_FFFF] {
            var mutated = valid
            for index in 0..<4 { mutated[5 + index] = UInt8(truncatingIfNeeded: tag >> (8 * UInt32(index))) }
            XCTAssertThrowsError(try AuthorityWitness.decode(mutated), "algorithm tag \(tag)")
        }
        // A variant tag other than 0 and 1.
        var badVariant = valid
        badVariant[0] = 2
        XCTAssertThrowsError(try AuthorityWitness.decode(badVariant))
        // A key count (bytes 10..<18) that disagrees with its field length.
        var badCount = valid
        badCount[10] = 32
        XCTAssertThrowsError(try AuthorityWitness.decode(badCount))
        // Truncated, and a trailing byte.
        XCTAssertThrowsError(try AuthorityWitness.decode(valid.dropLast()))
        XCTAssertThrowsError(try AuthorityWitness.decode(valid + Data([0])))
    }

    func testBindingComparesTheAccountTheWitnessBuilds() throws {
        let key = try SigningKey.ed25519(privateKey: Data(repeating: 0x35, count: 32))
        let other = try SigningKey.ed25519(privateKey: Data(repeating: 0x36, count: 32))
        let account = try AccountAddress.parseEncoded(
            try AccountId.make(publicKey: key.publicKey(), algorithm: "ed25519")
        )
        let witness = try SingleInstructionSwiftNoritoEncoder.authorityWitness(of: key)
        XCTAssertTrue(AccountIdCodec.binds(witness, account: account))
        XCTAssertTrue(AccountIdCodec.binds(witness, authorityPayload: AccountIdCodec.encode(account)))
        XCTAssertFalse(AccountIdCodec.binds(try SingleInstructionSwiftNoritoEncoder.authorityWitness(of: other),
                                            account: account))
        // The same key under another algorithm tag builds another account.
        XCTAssertFalse(AccountIdCodec.binds(.single(algorithm: .secp256k1, publicKey: try key.publicKey()),
                                            account: account))
        XCTAssertFalse(AccountIdCodec.binds(try v5Witness(), account: account))
    }

    func testSignedTransactionCarriesTheSignerWitnessAndRefusesAnotherKey() throws {
        let key = try SigningKey.ed25519(privateKey: Data(repeating: 0x35, count: 32))
        let other = try SigningKey.ed25519(privateKey: Data(repeating: 0x36, count: 32))
        let authority = try AccountId.make(publicKey: key.publicKey(), algorithm: "ed25519")
        let payload = try CanonicalUnsignedTransactionTestSupport.genericPayload(authority: authority)
        let signature = try key.sign(IrohaHash.hash(payload))
        let witness = try SingleInstructionSwiftNoritoEncoder.authorityWitness(of: key)
        let envelope = try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, signature: signature, authorityWitness: witness
        )
        // signature, payload, no multisig bundle, then the witness as the fourth field.
        var reader = CanonicalNoritoReader(data: envelope.signedTransaction)
        _ = try reader.readField(layout: .compact)
        XCTAssertEqual(try reader.readField(layout: .compact), payload)
        XCTAssertEqual(try reader.readField(layout: .compact), Data([0]))
        XCTAssertEqual(try reader.readField(layout: .compact), witness.encode())
        XCTAssertNoThrow(try reader.requireFinished())
        let inspected = try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            envelope.norito, context: "signed"
        )
        XCTAssertEqual(inspected.signerPublicKey, try key.publicKey())
        let locallySigned = try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, signingKey: key
        )
        XCTAssertEqual(try canonicalSignedTransactionUsingReferenceSignature(
            locallySigned, referenceWire: envelope.norito
        ), envelope.norito)
        XCTAssertEqual(locallySigned.transactionHash, envelope.transactionHash)
        XCTAssertEqual(try canonicalSignedTransactionPayload(locallySigned.signedTransaction), payload)
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, signingKey: other
        ))

        // A key that does not build the authority forms no signed transaction.
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload,
            signature: try other.sign(IrohaHash.hash(payload)),
            authorityWitness: try SingleInstructionSwiftNoritoEncoder.authorityWitness(of: other)
        ))
        XCTAssertThrowsError(try InstructionTransactionV1.envelope(
            payload: payload,
            signature: try other.sign(InstructionTransactionV1.signingMessage(payload: payload)),
            ed25519PublicKey: try other.publicKey()
        ))
        // A matching public key still has to verify the supplied signature.
        XCTAssertThrowsError(try InstructionTransactionV1.envelope(
            payload: payload,
            signature: try other.sign(InstructionTransactionV1.signingMessage(payload: payload)),
            ed25519PublicKey: try key.publicKey()
        ))
        XCTAssertEqual(try InstructionTransactionV1.envelope(
            payload: payload, signature: signature, ed25519PublicKey: key.publicKey()
        ).norito, envelope.norito)

        // The three-field form without a witness is no signed transaction.
        var threeFields = NoritoLayoutWriter(layout: .compact)
        var fields = CanonicalNoritoReader(data: envelope.signedTransaction)
        for _ in 0..<3 { threeFields.writeField(try fields.readField(layout: .compact)) }
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            Data([1]) + threeFields.data, context: "three fields"
        ))
        XCTAssertThrowsError(try canonicalSignedTransactionPayload(threeFields.data))
        var substituted = threeFields
        substituted.writeField(try SingleInstructionSwiftNoritoEncoder.authorityWitness(of: other).encode())
        XCTAssertThrowsError(try canonicalSignedTransactionPayload(substituted.data))
        // A multisig witness is refused by the single-signature inspection.
        var multisig = threeFields
        multisig.writeField(try v5Witness().encode())
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            Data([1]) + multisig.data, context: "multisig witness"
        ))
    }

    func testSigningRequiresBoundAuthorityBeforeCallingSigner() throws {
        let key = try Keypair(privateKeyBytes: Data(repeating: 0x35, count: 32))
        let other = try Keypair(privateKeyBytes: Data(repeating: 0x36, count: 32))
        let payload = try CanonicalUnsignedTransactionTestSupport.genericPayload(authority: key.accountId())
        let witness = AuthorityWitness.single(algorithm: .ed25519, publicKey: key.publicKey)
        var calls = 0
        func sign() throws -> Data {
            calls += 1
            return try key.sign(IrohaHash.hash(payload))
        }
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload,
            authorityWitness: .single(algorithm: .ed25519, publicKey: other.publicKey),
            makeSignature: sign
        ))
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: Data(), authorityWitness: witness, makeSignature: sign
        ))
        XCTAssertEqual(calls, 0)
        let signed = try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, authorityWitness: witness, makeSignature: sign
        )
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            signed.norito, context: "bound signer"
        ).signerPublicKey, key.publicKey)
    }

    func testSingleSignatureCannotAuthorizeMatchingMultisigAccountWithoutBundle() throws {
        let witness = try v5Witness()
        let account = AccountAddress(idBytes: try XCTUnwrap(AccountIdCodec.id(of: witness)))
        let payload = try CanonicalUnsignedTransactionTestSupport.genericPayload(
            authority: account.toI105(chainDiscriminant: 753)
        )
        let authority = try SingleInstructionSwiftNoritoEncoder.payloadAuthority(payload, layout: .compact)
        XCTAssertTrue(AccountIdCodec.binds(witness, authorityPayload: authority))
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, signature: Data(repeating: 0, count: 64), authorityWitness: witness
        ))
        XCTAssertThrowsError(try SingleInstructionSwiftNoritoEncoder.signedEnvelope(
            transactionPayload: payload, authorityWitness: witness
        ) {
            XCTFail("A multisig authority cannot request a single signature without a bundle")
            return Data()
        })
    }

    func testDetachedFinalizeWritesTheWitnessAndRefusesAnotherSigner() throws {
        let key = try SigningKey.ed25519(privateKey: Data(repeating: 0x35, count: 32))
        let other = try SigningKey.ed25519(privateKey: Data(repeating: 0x36, count: 32))
        let authority = try AccountId.make(publicKey: key.publicKey(), algorithm: "ed25519")
        let payload = try CanonicalUnsignedTransactionTestSupport.genericPayload(authority: authority)
        let finalized = try ToriiCanonicalTransactionDraft.finalize(
            transactionPayload: payload,
            publicKey: try key.publicKey(),
            signature: try key.sign(IrohaHash.hash(payload))
        )
        let inspected = try ToriiCanonicalTransactionDraft.inspectVersionedSignedTransaction(
            finalized.signedTransaction, context: "finalized"
        )
        XCTAssertEqual(inspected.signerPublicKey, try key.publicKey())
        XCTAssertThrowsError(try ToriiCanonicalTransactionDraft.finalize(
            transactionPayload: payload,
            publicKey: try other.publicKey(),
            signature: try other.sign(IrohaHash.hash(payload))
        ))
    }

    func testCanonicalRequestNamesTheSigningKey() throws {
        let key = try SigningKey.ed25519(privateKey: Data(repeating: 0x35, count: 32))
        let account = try AccountId.make(publicKey: key.publicKey(), algorithm: "ed25519")
        let headers = try CanonicalRequest.signingHeaders(
            accountId: account,
            networkId: TestNetworkIds.canonical,
            method: "GET",
            path: "/v1/accounts",
            signer: key,
            timestampMs: 1,
            nonce: "witness-header"
        )
        XCTAssertEqual(headers[ToriiCanonicalRequest.headerPublicKey], try key.publicKey().base64EncodedString())
        XCTAssertEqual(try key.canonicalPublicKeyPayload(), try key.publicKey())
    }
}
