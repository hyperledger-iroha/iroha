// Exercise the public-by-id route with a real game instruction and a certified native cut.
async fn game_session_proof_get(
    fixture: &RuntimeApiRouterFixture,
    path: &str,
    accept: &str,
    expected: StatusCode,
) -> axum::body::Bytes {
    let mut request = Request::builder()
        .uri(path)
        .header(axum::http::header::ACCEPT, accept)
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(crate::loopback_connect_info());
    let response = fixture.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    if status == StatusCode::OK {
        let content_type = response.headers()[axum::http::header::CONTENT_TYPE]
            .to_str()
            .unwrap();
        assert_eq!(content_type.split(';').next(), Some(accept));
        assert_eq!(
            response.headers()[axum::http::header::CACHE_CONTROL],
            "private, no-store"
        );
    }
    let bytes = axum::body::to_bytes(response.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&bytes));
    bytes
}

fn game_session_proof_fixture(keyed: bool) -> (PoolProofFixture, Hash) {
    use iroha_data_model::{
        execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
        game::{GameAccessV1, GameManifestV1, GamePayoutPolicyV1},
        isi::game::OpenGameSessionV1,
    };
    let mut fixture = configured_pool_proof_fixture(keyed, |cfg| {
        cfg.torii.query_fanout_max_working_set_bytes = 768_000_000u64.into();
        cfg.torii.query_fanout_max_retained_bytes = 2_048_000_000u64.into();
    });
    let id = Hash::new(b"public-by-id-session");
    let open = OpenGameSessionV1::new(
        id,
        GameManifestV1 {
            version: 1,
            application_id: Hash::new(b"game-keyed-state-http"),
            profile_id: iroha_core_privacy::execution_proofs::race_profile_id_v1(),
            application_parameters: norito::codec::encode_adaptive(&RaceTrackV1::NeonTokyo),
            min_participants: 2,
            max_participants: 2,
            batch_ticks: 6,
            max_ticks: RACE_MAX_TICKS_V1,
            max_input_bytes: 12,
            max_participant_data_bytes: 1,
            access: GameAccessV1::Public,
            payout_policy: GamePayoutPolicyV1::NoPayout,
        },
        fixture.asset.clone(),
        iroha_primitives::numeric::Quantity::zero(),
        10,
    );
    let transaction = fixture
        .chain
        .sign(&iroha_test_samples::ALICE_KEYPAIR, [open.into()], 1_500);
    assert_eq!(fixture.chain.commit_at(2_000, vec![transaction]), [true]);
    (fixture, id)
}

// Verify exactly the prefix for the session read. Each test voter reads its
// own original execution and owns a separate private signing lock.
#[inline(never)]
fn authenticated_game_session_tip(
    chain: &iroha_core::sumeragi::test_chain::CertifiedTestChain,
) -> iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock {
    use iroha_core::sumeragi::{
        finality::{build_proof, pq::PqFinalitySignerV1},
        node::NodeIdentity,
    };
    use iroha_data_model::sumeragi_finality::pq::SumeragiPqVerifierV1;
    let directory = tempfile::tempdir().unwrap();
    let view = chain.state().view();
    let genesis = build_proof(&view, 1).unwrap();
    let keys: Vec<_> = (1..=4)
        .map(|slot| KeyPair::from_seed(vec![slot; 32], Algorithm::MlDsa))
        .collect();
    let mut verifier = SumeragiPqVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        view.chain_id().as_ref(),
        genesis.committee.clone(),
        keys.iter().map(|key| key.public_key().clone()).collect(),
    )
    .unwrap();
    verifier.verify_genesis(&genesis).unwrap();
    let signers: Vec<_> = keys
        .into_iter()
        .enumerate()
        .map(|(slot, key)| {
            let identity = NodeIdentity {
                node_id: chain.validators()[slot].0.clone(),
                config_fingerprint: Hash::new(b"game-session-proof"),
            };
            PqFinalitySignerV1::create(
                &directory.path().join(format!("validator-{slot}")),
                chain.network_id(),
                &identity,
                key,
            )
            .unwrap()
        })
        .collect();
    let mut advance = |height| {
        let local = build_proof(&view, height).unwrap();
        let quorum = verifier.challenge(&local, None).unwrap().quorum();
        let votes: Vec<_> = signers
            .iter()
            .take(quorum)
            .map(|signer| {
                let (proof, slot, signature) = signer.sign(&view, &verifier, None).unwrap();
                assert_eq!(proof, local);
                (slot, signature)
            })
            .collect();
        verifier.verify(&local, None, &votes).unwrap()
    };
    advance(2);
    advance(3)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_session_proof_authenticates_one_public_row_and_refuses_other_selectors() {
    use iroha_core::state::WorldReadOnly as _;
    use iroha_data_model::sumeragi_finality::{
        KeyedStateRowsV1, SelectedStateSchemaV1, keyed_state::StateKeyV1,
    };
    use mv::storage::StorageReadOnly as _;
    let (f, id) = game_session_proof_fixture(true);
    let path = format!("/v1/games/sessions/{id}/proof");
    let norito =
        game_session_proof_get(&f.fixture, &path, "application/x-norito", StatusCode::OK).await;
    let json = game_session_proof_get(&f.fixture, &path, "application/json", StatusCode::OK).await;
    let mut proof: KeyedStateRowsV1 = norito::decode_canonical(&norito).unwrap();
    let decoded: KeyedStateRowsV1 = norito::json::from_slice(&json).unwrap();
    assert_eq!(norito::encode_canonical(&decoded).unwrap(), norito.as_ref());
    {
        let tip = authenticated_game_session_tip(&f.chain);
        let view = f.chain.state().view();
        let schema = SelectedStateSchemaV1::from_selection(
            view.world().runtime_selection(),
            &iroha_core::runtime::release_catalog().unwrap().definitions,
        )
        .unwrap();
        let keys = [StateKeyV1 {
            table: "world.game_sessions".to_owned(),
            key: norito::codec::encode_adaptive(&id),
        }];
        proof.verify(&tip, &schema, &keys).unwrap();
        let expected = view.world().game_sessions().get(&id).unwrap();
        assert_eq!(
            proof.rows[0].value.as_ref().unwrap(),
            &norito::codec::encode_adaptive(expected)
        );
        proof.rows[0].value.as_mut().unwrap()[0] ^= 1;
        assert!(proof.verify(&tip, &schema, &keys).is_err());
    }
    game_session_proof_get(
        &f.fixture,
        &format!("{path}?table=world.accounts"),
        "application/json",
        StatusCode::BAD_REQUEST,
    )
    .await;
    game_session_proof_get(
        &f.fixture,
        &format!("/v1/games/sessions/{}/proof", Hash::new(b"absent")),
        "application/json",
        StatusCode::NOT_FOUND,
    )
    .await;
    f.fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_session_proof_refuses_an_uncommitted_keyed_tree_on_lthash() {
    let (f, id) = game_session_proof_fixture(false);
    game_session_proof_get(
        &f.fixture,
        &format!("/v1/games/sessions/{id}/proof"),
        "application/x-norito",
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    f.fixture.shutdown().await;
}
