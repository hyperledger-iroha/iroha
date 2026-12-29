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
        if path.ends_with("/proof") {
            assert_eq!(
                response.headers()[axum::http::header::CACHE_CONTROL],
                "private, no-store"
            );
        }
    }
    let bytes = axum::body::to_bytes(response.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&bytes));
    bytes
}

fn game_session_proof_fixture(keyed: bool, replay: bool) -> (PoolProofFixture, Hash) {
    use iroha_data_model::{
        execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
        game::{GameAccessV1, GameManifestV1, GamePayoutPolicyV1},
        isi::game::OpenGameSessionV1,
    };
    let mut fixture = configured_pool_proof_world(
        keyed,
        |cfg| {
            cfg.torii.query_fanout_max_working_set_bytes = 768_000_000u64.into();
            cfg.torii.query_fanout_max_retained_bytes = 2_048_000_000u64.into();
        },
        |world| {
            if replay {
                iroha_core::runtime::stock_replay::install_for_test(world);
            }
        },
    );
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
    check_game_session_projection(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn game_session_proof_uses_selected_table_even_for_an_ordinary_game() {
    check_game_session_projection(true).await;
}

async fn check_game_session_projection(replay: bool) {
    use iroha_core::state::WorldReadOnly as _;
    use iroha_data_model::sumeragi_finality::{
        KeyedStateRowsV1, SelectedStateSchemaV1, keyed_state::StateKeyV1,
    };
    use mv::storage::StorageReadOnly as _;
    let (f, id) = game_session_proof_fixture(true, replay);
    let capabilities = game_session_proof_get(
        &f.fixture,
        "/v1/games/capabilities",
        "application/json",
        StatusCode::OK,
    )
    .await;
    let capabilities: norito::json::Value = norito::json::from_slice(&capabilities).unwrap();
    let stock_id =
        norito::json::to_value(&iroha_data_model::game::stock_replay_profile_id_v1()).unwrap();
    assert_eq!(
        capabilities["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|profile| profile["profile_id"] == stock_id),
        replay,
    );
    // Without the Stock release a dispute has no minimum time.
    for (field, value) in [
        ("input_window_blocks", 15),
        ("input_window_ms", if replay { 90_000 } else { 0 }),
        ("checkpoint_window_blocks", 30),
        ("checkpoint_window_ms", if replay { 180_000 } else { 0 }),
    ] {
        assert_eq!(
            capabilities[field],
            norito::json::Value::from(value),
            "{field}"
        );
    }
    let list = game_session_proof_get(
        &f.fixture,
        "/v1/games/sessions",
        "application/json",
        StatusCode::OK,
    )
    .await;
    let list: norito::json::Value = norito::json::from_slice(&list).unwrap();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        list["items"][0]["session_id"],
        norito::json::to_value(&id).unwrap()
    );
    let direct = game_session_proof_get(
        &f.fixture,
        &format!("/v1/games/sessions/{id}"),
        "application/json",
        StatusCode::OK,
    )
    .await;
    // The published schemas are written by hand, so hold them to the real replies.
    let record = if replay {
        "ReplayGameSessionV1"
    } else {
        "GameSessionRecordV1"
    };
    let returned: norito::json::Value = norito::json::from_slice(&direct).unwrap();
    for (name, reply) in [("GameCapabilitiesV1", &capabilities), (record, &returned)] {
        let schema = &crate::openapi::compiled_spec()["components"]["schemas"][name];
        let required: std::collections::BTreeSet<_> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field.as_str().unwrap())
            .collect();
        let fields = |value: &norito::json::Value| -> Vec<String> {
            value.as_object().unwrap().keys().cloned().collect()
        };
        assert_eq!(fields(reply), Vec::from_iter(required), "{name}");
        assert_eq!(fields(reply), fields(&schema["properties"]), "{name}");
    }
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
        let mut keys = [StateKeyV1 {
            table: if replay {
                "world.replay_game_sessions"
            } else {
                "world.game_sessions"
            }
            .to_owned(),
            key: norito::codec::encode_adaptive(&id),
        }];
        proof.verify(&tip, &schema, &keys).unwrap();
        let original = proof.rows[0].value.as_deref().unwrap();
        if replay {
            let expected = view.world().replay_game_sessions().get(&id).unwrap();
            norito::codec::verify_exact_payload(expected, original).unwrap();
            assert_eq!(direct.as_ref(), norito::json::to_vec(expected).unwrap());
        } else {
            let expected = view.world().game_sessions().get(&id).unwrap();
            assert_eq!(original, norito::codec::encode_adaptive(expected));
            assert_eq!(direct.as_ref(), norito::json::to_vec(expected).unwrap());
        }
        let other_table = if replay {
            "world.game_sessions"
        } else {
            "world.replay_game_sessions"
        };
        let table = std::mem::replace(&mut keys[0].table, other_table.to_owned());
        assert!(proof.verify(&tip, &schema, &keys).is_err());
        keys[0].table = table;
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
    let (f, id) = game_session_proof_fixture(false, false);
    game_session_proof_get(
        &f.fixture,
        &format!("/v1/games/sessions/{id}/proof"),
        "application/x-norito",
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    f.fixture.shutdown().await;
}
