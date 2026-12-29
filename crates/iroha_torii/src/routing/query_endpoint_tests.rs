use super::*;
use axum::http::StatusCode;
use iroha_core::{
    block::BlockBuilder,
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute as _,
    state::{State, World},
    sumeragi::network_topology::Topology,
};
use tower::ServiceExt; // Router::oneshot
fn checked_query_endpoint_keypair(
    seed: u8,
    algorithm: iroha_crypto::Algorithm,
) -> iroha_crypto::KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, "query endpoint test fixture")
}
#[tokio::test]
async fn handle_queries_iterable_assets_non_empty() {
    use iroha_data_model::query::{
        QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::QueryParams,
    };
    let alice_keypair = checked_query_endpoint_keypair(0x8E, iroha_crypto::Algorithm::Ed25519);
    let alice_id: AccountId = AccountId::new(alice_keypair.public_key().clone());
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&alice_id);
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let asset_def_id: AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&alice_id);
    let asset_id = AssetId::new(asset_def_id, alice_id.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(13_u32));
    let world = World::with_assets([domain], [account], [asset_def], [asset], []);
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    use iroha_data_model::query::ErasedIterQuery;
    let payload = norito::codec::Encode::encode(&FindAssets);
    let qbox: QueryBox<QueryOutputBatchBox> = Box::new(ErasedIterQuery::<Asset>::new(
        CompoundPredicate::<Asset>::PASS,
        SelectorTuple::<Asset>::default(),
        payload,
    ));
    let iter = QueryWithParams::new(&qbox, QueryParams::default());
    let payload = QueryRequest::Start(iter).with_authority(alice_id.clone());
    let signed = payload.sign(&alice_keypair);
    let response = handle_queries_with_opts(
        LiveQueryStore::start_test(),
        state.clone(),
        signed,
        MaybeTelemetry::for_tests(),
        crate::NoritoQuery(QueryOptions::default()),
        crate::utils::ResponseFormat::Norito,
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let resp: QueryResponse = norito::decode_from_bytes(body.as_ref()).unwrap();
    let QueryResponse::Iterable(first) = resp else {
        panic!("expected iterable")
    };
    let (batch, _, _) = first.into_parts();
    let v = match batch.into_iter().next().unwrap() {
        QueryOutputBatchBox::Asset(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert!(
        v.iter()
            .any(|a| a.id() == &asset_id && *a.value() == Quantity::from(13_u32))
    );
}
#[tokio::test]
async fn handle_queries_rejects_fetch_size_above_max() {
    use iroha_data_model::query::{
        QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::{FetchSize, MAX_FETCH_SIZE, QueryParams},
    };
    let alice_keypair = checked_query_endpoint_keypair(0x8F, iroha_crypto::Algorithm::Ed25519);
    let alice_id: AccountId = AccountId::new(alice_keypair.public_key().clone());
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let over_max = MAX_FETCH_SIZE.checked_add(1).unwrap();
    use iroha_data_model::query::ErasedIterQuery;
    let payload = norito::codec::Encode::encode(&FindAssets);
    let qbox: QueryBox<QueryOutputBatchBox> = Box::new(ErasedIterQuery::<Asset>::new(
        CompoundPredicate::<Asset>::PASS,
        SelectorTuple::<Asset>::default(),
        payload,
    ));
    let iter = QueryWithParams::new(
        &qbox,
        QueryParams {
            fetch_size: FetchSize::new(Some(over_max)),
            ..QueryParams::default()
        },
    );
    let payload = QueryRequest::Start(iter).with_authority(alice_id.clone());
    let signed = payload.sign(&alice_keypair);
    let err = handle_queries_with_opts(
        LiveQueryStore::start_test(),
        state.clone(),
        signed,
        MaybeTelemetry::for_tests(),
        crate::NoritoQuery(QueryOptions::default()),
        crate::utils::ResponseFormat::Norito,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::FetchSizeTooBig
        ))
    ));
}
#[tokio::test]
async fn handle_queries_rejects_invalid_signature() {
    use iroha_data_model::query::{
        QueryRequest, prelude::SingularQueryBox, runtime::prelude::FindAbiVersion,
    };
    let authority_key = checked_query_endpoint_keypair(0x90, iroha_crypto::Algorithm::Ed25519);
    let signer_key = checked_query_endpoint_keypair(0x91, iroha_crypto::Algorithm::Ed25519);
    let authority = AccountId::new(authority_key.public_key().clone());
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let payload = QueryRequest::Singular(SingularQueryBox::FindAbiVersion(FindAbiVersion))
        .with_authority(authority);
    let signed = payload.sign(&signer_key);
    let err = handle_queries_with_opts(
        LiveQueryStore::start_test(),
        state,
        signed,
        MaybeTelemetry::for_tests(),
        crate::NoritoQuery(QueryOptions::default()),
        crate::utils::ResponseFormat::Norito,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        Error::Query(iroha_data_model::ValidationFail::NotPermitted(_))
    ));
}
#[tokio::test]
async fn get_proof_record_not_found_maps_404() {
    use axum::routing::get;
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let app = Router::new().route(
        "/v1/proofs/{id}",
        get({
            let state = state.clone();
            move |axum::extract::Path(id): axum::extract::Path<String>| async move {
                handle_get_proof_record(state, axum::extract::Path(id)).await
            }
        }),
    );
    let req = http::Request::builder()
        .method("GET")
        .uri(
            "/v1/proofs/halo2/ipa:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .body(axum::body::Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
#[tokio::test]
async fn proofs_roundtrip_and_query_via_torii() {
    use axum::extract::Path as AxumPath;
    use iroha_core::{
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::Execute as _,
        state::{State, World},
    };
    use iroha_data_model::prelude as dm;
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let header = dm::BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 0, 0);
    let latest_block = {
        let view = state.view();
        view.latest_block()
    };
    let mut block = state.block(header);
    let mut stx = block.transaction();
    use iroha_core::zk::test_utils::halo2_fixture_envelope;
    use iroha_data_model::proof;
    type Ident = String;
    let backend: Ident = "halo2/ipa".into();
    let circuit_id = "tiny-add-public";
    let envelope_circuit_id = "halo2/ipa:tiny-add-public";
    let seed_fixture = halo2_fixture_envelope(envelope_circuit_id, [0; 32]);
    let vk_box = seed_fixture
        .vk_box(backend.clone())
        .unwrap_or_else(|| proof::VerifyingKeyBox::new(backend.clone(), vec![0xAA, 0xBB]));
    let vk_commitment = iroha_core::zk::hash_vk(&vk_box);
    let fixture = halo2_fixture_envelope(envelope_circuit_id, vk_commitment);
    let proof = fixture.proof_box(backend.clone());
    let vk_id = proof::VerifyingKeyId::new(backend.clone(), "torii_proof_smoke_vk");
    let mut vk_record = proof::VerifyingKeyRecord::new_with_owner(
        1,
        circuit_id,
        None,
        "test",
        iroha_data_model::zk::BackendTag::Halo2IpaPasta,
        "pallas",
        fixture.schema_hash,
        vk_commitment,
    );
    vk_record.vk_len = u32::try_from(vk_box.bytes.len()).unwrap();
    vk_record.max_proof_bytes = 1024 * 1024;
    vk_record.gas_schedule_id = Some("halo2_default".into());
    vk_record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    vk_record.key = Some(vk_box);
    stx.world
        .verifying_keys_mut_for_testing()
        .insert(vk_id.clone(), vk_record);
    stx.world
        .verifying_keys_by_circuit_mut_for_testing()
        .insert((circuit_id.into(), 1), vk_id.clone());
    let attachment = proof::ProofAttachment {
        backend: backend.clone(),
        proof: proof.clone(),
        vk_ref: vk_id,
        vk_commitment: Some(vk_commitment),
        envelope_hash: None,
        lane_privacy: None,
    };
    use iroha_data_model::isi;
    let isi: dm::InstructionBox = isi::zk::VerifyProof::new(attachment).into();
    let authority: dm::AccountId =
        dm::AccountId::parse_encoded("sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE")
            .map(iroha_data_model::account::ParsedAccountId::into_account_id)
            .unwrap();
    isi.execute(&authority, &mut stx).unwrap();
    stx.apply();
    let leader = checked_query_endpoint_keypair(0x92, iroha_crypto::Algorithm::BlsNormal);
    let _topo = iroha_core::sumeragi::network_topology::Topology::new(vec![
        iroha_data_model::peer::PeerId::new(leader.public_key().clone()),
    ]);
    let unverified = iroha_core::block::BlockBuilder::new(vec![dummy_accepted_transaction()])
        .chain(0, latest_block.as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let valid = unverified
        .clone()
        .validate_and_record_transactions(&mut block)
        .unpack(|_| {});
    let _committed = valid.clone().commit(&_topo).unpack(|_| {}).unwrap();
    let _ = block.commit();
    let arr = iroha_core::zk::hash_proof(&proof);
    let pid = proof::ProofId {
        backend,
        proof_hash: arr,
    };
    let pid_str = format!("{}", pid);
    let resp = handle_get_proof_record(state.clone(), AxumPath(pid_str))
        .await
        .unwrap();
    let rec = resp.0;
    assert!(matches!(
        rec.status,
        proof::ProofStatus::Verified | proof::ProofStatus::Rejected
    ));
    assert_eq!(rec.id.proof_hash, arr);
}
