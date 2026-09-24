use std::time::Instant;

use iroha_crypto::MerkleTree;
use iroha_data_model::block::consensus_v2::{
    HeightContextId, NATIVE_AMX_APPLICATION_MANIFEST_VERSION, NativeAmxApplicationManifestLeafV1,
    NativeAmxApplicationManifestMemberV1,
};
use iroha_torii_shared::native_amx_manifest::{
    NativeAmxApplicationManifestWitnessV1, NativeAmxScopedTransactionEvidenceV1,
    NativeAmxScopedTransactionInclusionV1,
};

use super::protocol4_transaction_finality::verify_joined_transaction_evidence;

struct Protocol4ReceiptFixture {
    signed: SignedTransaction,
    details: PipelineTransactionDetailsResponse,
    proof: BridgeFinalityProof,
    evidence: NativeAmxScopedTransactionEvidenceV1,
    checkpoint: Protocol4FinalityCheckpoint,
    height: NonZeroU64,
    dataspace: DataSpaceId,
}

fn protocol4_receipt_fixture() -> Protocol4ReceiptFixture {
    let (height, block, committed) = canonical_executed_network_fixture(2, false, 1);
    let TransactionEntrypoint::External(signed) = committed.entrypoint() else {
        panic!("selected canonical entrypoint is external");
    };
    let signed = signed.clone();
    let wire = block.encode_wire().expect("canonical executed block wire");
    let dataspace = DataSpaceId::new(8);
    let leaf = NativeAmxApplicationManifestLeafV1 {
        version: NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
        lane_id: LaneId::new(7),
        dataspace_id: dataspace,
        lane_incarnation: Hash::new(b"protocol4 receipt lane incarnation"),
        participant_height: 1,
        participant_view: 0,
        predecessor_height: 0,
        predecessor_descriptor_hash: None,
        descriptor_hash: Hash::new(b"protocol4 receipt participant descriptor"),
        proposal_hash: Hash::new(b"protocol4 receipt participant proposal"),
        settlement_hash: HashOf::from_untyped_unchecked(Hash::new(
            b"protocol4 receipt participant settlement",
        )),
        previous_native_settlement_hash: None,
        members: vec![NativeAmxApplicationManifestMemberV1 {
            entrypoint_index: u64::from(committed.entrypoint_proof().leaf_index()),
            source_id: [0xA3; Hash::LENGTH],
            entrypoint_hash: signed.hash_as_entrypoint(),
            result_hash: committed.result().hash(),
        }],
        application_block_height: height.get(),
        application_block_hash: block.hash(),
        executed_block_wire_hash: Hash::new(&wire),
    };
    leaf.validate()
        .expect("canonical Native AMX application leaf");
    let tree = [HashOf::new(&leaf)].into_iter().collect::<MerkleTree<_>>();
    let manifest_root = Hash::from(tree.root().expect("one manifest leaf"));
    let execution =
        ExecutionCommitment::new_with_native_amx_application_manifest_without_merge_carrier(
            Hash::new(b"protocol4 receipt parent state"),
            Hash::new(b"protocol4 receipt post state"),
            Hash::new(b"protocol4 receipt ordinary writes"),
            None,
            0,
            NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
            manifest_root,
            1,
            wire.len() as u64,
            Hash::new(&wire),
        )
        .expect("canonical manifest commitment")
        .with_transaction_commitments_from_block(&block)
        .expect("exact selective input and output commitments");
    let (proof, _, mut verifier) =
        bridge_finality_chain_fixture_for_block_with_commitment(Some(&block), Some(execution));
    verifier
        .verify(&proof)
        .expect("fixture finality has real BLS quorum and PoPs");
    let witness = NativeAmxApplicationManifestWitnessV1 {
        block_height: height.get(),
        entrypoint_hash: signed.hash_as_entrypoint(),
        result_hash: committed.result().hash(),
        leaf,
        leaf_index: 0,
        proof: tree.get_proof(0).expect("one-leaf manifest inclusion"),
        manifest_root,
        manifest_leaf_count: 1,
        finality_artifact_hash: HashOf::new(&proof.finality_artifact),
    };
    let checkpoint = Protocol4FinalityCheckpoint::new(
        *test_network_id().as_genesis_hash(),
        height,
        proof.finality_artifact.context_id(),
    );
    let inclusion = NativeAmxScopedTransactionInclusionV1 {
        block_hash: *committed.block_hash(),
        entrypoint_hash: *committed.entrypoint_hash(),
        entrypoint_proof: committed.entrypoint_proof().clone(),
        output_hash: *committed.output_hash(),
        output_proof: committed.output_proof().clone(),
        output: committed.output().clone(),
    };
    Protocol4ReceiptFixture {
        signed,
        details: PipelineTransactionDetailsResponse {
            hash: committed.entrypoint_hash().to_string(),
            transaction: committed,
        },
        proof,
        evidence: NativeAmxScopedTransactionEvidenceV1 { inclusion, witness },
        checkpoint,
        height,
        dataspace,
    }
}

#[test]
fn protocol4_receipt_joins_signed_quorum_selective_result_and_exact_dataspace() {
    let fixture = protocol4_receipt_fixture();
    let finality_response = mk_response(
        StatusCode::OK,
        norito::to_bytes(&fixture.proof).expect("encode finality"),
        Some(APPLICATION_NORITO),
    );
    let evidence_response = mk_response(
        StatusCode::OK,
        norito::to_bytes(&fixture.evidence).expect("encode scoped evidence"),
        Some(APPLICATION_NORITO),
    );
    let snapshots: Arc<Mutex<Vec<RequestSnapshot>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&snapshots);
    let receipt = with_mock_http(
        move |snapshot| {
            let response = match snapshot.url.path() {
                "/v1/pipeline/transactions/amx-manifest-witness/8" => evidence_response.clone(),
                "/v1/bridge/finality/1" => finality_response.clone(),
                path => return Err(eyre!("unexpected protocol4 route: {path}")),
            };
            seen.lock().expect("lock protocol4 requests").push(snapshot);
            Ok(response)
        },
        |transport| {
            // The signed scoped route also admits an exact dataspace reader.
            let mut client = client_with_base_url(base_url());
            let private_key: crate::crypto::PrivateKey =
                "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
                    .parse()
                    .expect("fixture transaction key");
            client.key_pair = KeyPair::from_private_key(private_key)
                .expect("fixture read signer matches transaction authority");
            client.account = fixture.signed.authority().clone();
            assert_eq!(
                AccountId::new(client.key_pair.public_key().clone()),
                client.account
            );
            let client = client
                .with_test_http_transport(transport)
                .with_request_deadline(Instant::now() + Duration::from_secs(30));
            mark_data_model_compatible(&client);
            client.get_verified_protocol4_transaction_finality_receipt(
                &fixture.signed,
                &fixture.checkpoint,
                fixture.dataspace,
                NonZeroU32::new(1).expect("one proof"),
            )
        },
    )
    .expect("exact protocol4 receipt verifies across the scoped and finality routes");
    assert_eq!(receipt.network_id(), test_network_id());
    assert_eq!(receipt.dataspace_id(), fixture.dataspace);
    assert_eq!(receipt.lane_id(), LaneId::new(7));
    assert_eq!(receipt.signed_transaction_hash(), fixture.signed.hash());
    assert_eq!(receipt.result(), fixture.details.transaction.result());
    assert_eq!(
        receipt.finality_artifact_hash(),
        HashOf::new(&fixture.proof.finality_artifact)
    );
    assert_eq!(
        receipt.application_manifest_root(),
        fixture.evidence.witness.manifest_root
    );
    assert_eq!(
        receipt.block_identity(),
        (fixture.height, fixture.proof.block_header.hash())
    );
    assert_eq!(receipt.next_checkpoint().height(), fixture.height);
    let snapshots = snapshots.lock().expect("lock protocol4 route snapshots");
    assert_eq!(
        snapshots
            .iter()
            .map(|snapshot| snapshot.url.path())
            .collect::<Vec<_>>(),
        [
            "/v1/pipeline/transactions/amx-manifest-witness/8",
            "/v1/bridge/finality/1",
        ]
    );
    assert_eq!(snapshots[0].method, HttpMethod::POST);
    assert_eq!(snapshots[1].method, HttpMethod::GET);

    let stored = receipt
        .proof_bundle()
        .canonical_bytes()
        .expect("persist canonical applied proof bundle");
    let reloaded = Protocol4TransactionProofBundleV1::from_canonical_bytes(&stored)
        .expect("reload canonical proof bundle as untrusted evidence");
    let replayed = reloaded
        .verify_applied(
            &fixture.signed,
            &fixture.checkpoint,
            fixture.dataspace,
            NonZeroU32::new(1).expect("one proof"),
        )
        .expect("independent checkpoint verifies persisted proof after restart");
    assert_eq!(replayed, receipt);
    let wrong_checkpoint = Protocol4FinalityCheckpoint::new(
        *test_network_id().as_genesis_hash(),
        fixture.height,
        HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
            b"untrusted replay context",
        ))),
    );
    assert!(
        reloaded
            .verify_applied(
                &fixture.signed,
                &wrong_checkpoint,
                fixture.dataspace,
                NonZeroU32::new(1).expect("one proof"),
            )
            .is_err(),
        "a stored bundle cannot create its own trust anchor"
    );
    let mut altered = stored;
    let final_byte = altered.last_mut().expect("nonempty canonical bundle");
    *final_byte ^= 1;
    if let Ok(decoded) = Protocol4TransactionProofBundleV1::from_canonical_bytes(&altered) {
        assert!(
            decoded
                .verify_applied(
                    &fixture.signed,
                    &fixture.checkpoint,
                    fixture.dataspace,
                    NonZeroU32::new(1).expect("one proof"),
                )
                .is_err(),
            "tampered canonical evidence cannot verify"
        );
    }
}

#[test]
fn protocol4_receipt_rejects_wrong_dataspace_member_result_and_artifact() {
    let fixture = protocol4_receipt_fixture();
    let verify = |expected_dataspace, evidence: &NativeAmxScopedTransactionEvidenceV1| {
        verify_joined_transaction_evidence(
            &fixture.signed,
            &fixture.checkpoint,
            expected_dataspace,
            fixture.height,
            &fixture.proof,
            evidence,
            std::slice::from_ref(&fixture.proof),
        )
    };
    assert!(verify(DataSpaceId::new(9), &fixture.evidence).is_err());
    assert!(verify(DataSpaceId::UNIVERSAL, &fixture.evidence).is_err());
    let mut wrong_member = fixture.evidence.clone();
    wrong_member.witness.entrypoint_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"wrong member"));
    assert!(verify(fixture.dataspace, &wrong_member).is_err());
    let mut wrong_result = fixture.evidence.clone();
    wrong_result.witness.result_hash = HashOf::from_untyped_unchecked(Hash::new(b"wrong result"));
    assert!(verify(fixture.dataspace, &wrong_result).is_err());
    let mut wrong_artifact = fixture.evidence.clone();
    wrong_artifact.witness.finality_artifact_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"wrong finality artifact"));
    assert!(verify(fixture.dataspace, &wrong_artifact).is_err());
    let mut wrong_root = fixture.evidence.clone();
    wrong_root.witness.manifest_root = Hash::new(b"wrong manifest root");
    assert!(verify(fixture.dataspace, &wrong_root).is_err());
    let mut wrong_input = fixture.evidence.clone();
    wrong_input.inclusion.entrypoint_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"wrong source transaction"));
    assert!(verify(fixture.dataspace, &wrong_input).is_err());
    let mut wrong_input_proof = fixture.evidence.clone();
    wrong_input_proof.inclusion.entrypoint_proof =
        iroha_crypto::MerkleProof::from_audit_path(1, vec![]);
    assert!(verify(fixture.dataspace, &wrong_input_proof).is_err());
    let mut wrong_output = fixture.evidence.clone();
    wrong_output.inclusion.output_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"wrong typed output"));
    assert!(verify(fixture.dataspace, &wrong_output).is_err());
    let mut wrong_output_proof = fixture.evidence.clone();
    wrong_output_proof.inclusion.output_proof =
        iroha_crypto::MerkleProof::from_audit_path(1, vec![]);
    assert!(verify(fixture.dataspace, &wrong_output_proof).is_err());
    let mut wrong_block = fixture.evidence.clone();
    wrong_block.inclusion.block_hash = HashOf::from_untyped_unchecked(Hash::new(b"wrong carrier"));
    assert!(verify(fixture.dataspace, &wrong_block).is_err());
    let wrong_network = Protocol4FinalityCheckpoint::new(
        HashOf::from_untyped_unchecked(Hash::new(b"foreign protocol4 genesis")),
        fixture.height,
        fixture.checkpoint.context_id(),
    );
    assert!(
        verify_joined_transaction_evidence(
            &fixture.signed,
            &wrong_network,
            fixture.dataspace,
            fixture.height,
            &fixture.proof,
            &fixture.evidence,
            std::slice::from_ref(&fixture.proof),
        )
        .is_err(),
        "a signed input from a different genesis cannot be verified"
    );
}

#[test]
fn protocol4_receipt_rejects_wrong_external_context_after_scoped_locator() {
    let fixture = protocol4_receipt_fixture();
    let wrong_checkpoint = Protocol4FinalityCheckpoint::new(
        *test_network_id().as_genesis_hash(),
        fixture.height,
        HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
            b"wrong independently trusted protocol4 context",
        ))),
    );
    let evidence_response = mk_response(
        StatusCode::OK,
        norito::to_bytes(&fixture.evidence).expect("encode exact scoped evidence"),
        Some(APPLICATION_NORITO),
    );
    let finality_response = mk_response(
        StatusCode::OK,
        norito::to_bytes(&fixture.proof).expect("encode finality"),
        Some(APPLICATION_NORITO),
    );
    let snapshots: Arc<Mutex<Vec<RequestSnapshot>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&snapshots);
    let error = with_mock_http(
        move |snapshot| {
            let response = match snapshot.url.path() {
                "/v1/pipeline/transactions/amx-manifest-witness/8" => evidence_response.clone(),
                "/v1/bridge/finality/1" => finality_response.clone(),
                _ => empty_response(StatusCode::NOT_FOUND),
            };
            seen.lock().expect("lock protocol4 requests").push(snapshot);
            Ok(response)
        },
        |transport| {
            let client = client_with_base_url(base_url())
                .with_test_http_transport(transport)
                .with_request_deadline(Instant::now() + Duration::from_secs(30));
            mark_data_model_compatible(&client);
            client.get_verified_protocol4_transaction_finality_receipt(
                &fixture.signed,
                &wrong_checkpoint,
                fixture.dataspace,
                NonZeroU32::new(1).expect("one proof"),
            )
        },
    )
    .expect_err("wrong external context cannot authenticate finality");
    assert!(error.to_string().contains("finality"), "{error}");
    assert_eq!(
        snapshots
            .lock()
            .expect("lock protocol4 requests")
            .iter()
            .map(|snapshot| snapshot.url.path())
            .collect::<Vec<_>>(),
        [
            "/v1/pipeline/transactions/amx-manifest-witness/8",
            "/v1/bridge/finality/1",
        ]
    );
}

#[test]
fn protocol4_receipt_requires_a_deadline_and_external_checkpoint_bound() {
    let fixture = protocol4_receipt_fixture();
    let client = client_with_base_url(base_url());
    mark_data_model_compatible(&client);
    let error = client
        .get_verified_protocol4_transaction_finality_receipt(
            &fixture.signed,
            &fixture.checkpoint,
            fixture.dataspace,
            NonZeroU32::new(1).expect("one proof"),
        )
        .expect_err("unbounded network operation must fail before HTTP");
    assert!(error.to_string().contains("absolute request deadline"));

    let mut ahead = fixture.evidence.clone();
    ahead.witness.block_height = fixture.height.get() + 1;
    let evidence_response = mk_response(
        StatusCode::OK,
        norito::to_bytes(&ahead).expect("encode untrusted future locator"),
        Some(APPLICATION_NORITO),
    );
    let error = with_mock_http(
        move |snapshot| match snapshot.url.path() {
            "/v1/pipeline/transactions/amx-manifest-witness/8" => Ok(evidence_response.clone()),
            path => Err(eyre!(
                "proof fetch must not start beyond caller bound: {path}"
            )),
        },
        |transport| {
            let client = client.with_test_http_transport(transport);
            let client = client.with_request_deadline(Instant::now() + Duration::from_secs(30));
            mark_data_model_compatible(&client);
            client.get_verified_protocol4_transaction_finality_receipt(
                &fixture.signed,
                &fixture.checkpoint,
                fixture.dataspace,
                NonZeroU32::new(1).expect("one proof"),
            )
        },
    )
    .expect_err("untrusted locator cannot exceed caller proof-walk bound");
    assert!(error.to_string().contains("proof-walk bound"), "{error}");
}
