// Certified State reads that meet a publishing block or one another.

/// Start `read` while a block holds the State for its publication, and return the answer.
async fn read_during_a_publication<T>(
    state: Arc<iroha_core::state::State>,
    read: impl std::future::Future<Output = T>,
) -> T {
    let (began, held) = tokio::sync::oneshot::channel();
    let publisher = std::thread::spawn(move || {
        state.with_held_view_publication_for_reader_test(|_| {
            began.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });
    });
    held.await.unwrap();
    let answer = read.await;
    publisher.join().unwrap();
    answer
}

fn absent_multisig_evidence_path() -> String {
    let [entrypoint, proposal, instructions] =
        [b"entrypoint".as_slice(), b"proposal", b"instructions"]
            .map(|name| hex::encode(Hash::new(name).as_ref()));
    let account = &*iroha_test_samples::ALICE_ID;
    format!("/v1/multisig/execution-evidence/{account}/{entrypoint}/{proposal}/{instructions}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_state_evidence_waits_for_a_publication_and_for_other_readers() {
    let (f, id) = game_session_proof_fixture(true, false);
    let accept = "application/json";
    for path in [
        format!("/v1/games/sessions/{id}/proof"),
        absent_multisig_evidence_path(),
    ] {
        let read = || game_session_proof_get(&f.fixture, &path, accept, StatusCode::OK);
        let alone = read().await;
        let during = read_during_a_publication(Arc::clone(f.chain.state()), read()).await;
        assert_eq!(during, alone, "{path}");
        for _ in 0..5 {
            for together in futures::future::join_all((0..20).map(|_| read())).await {
                assert_eq!(together, alone, "{path}");
            }
        }
    }
    f.fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_state_rows_wait_for_a_publication_and_for_other_readers() {
    let f = configured_pool_proof_fixture(true, |cfg| {
        cfg.torii.query_fanout_max_working_set_bytes = 768_000_000u64.into();
        cfg.torii.query_fanout_max_retained_bytes = 2_048_000_000u64.into();
    });
    let keys = iroha_core_privacy::ironwood_state_rows::ironwood_pool_rows(
        iroha_data_model::privacy::PrivacyPoolIdV1::new([0x71; 32]),
    )
    .unwrap();
    // The canonical encoding covers the block, the schema, every row and every witness.
    let read = || async {
        let (rows, length) = f.rows(&keys).await;
        (norito::encode_canonical(&rows).unwrap(), length)
    };
    let alone = read().await;
    let during = read_during_a_publication(Arc::clone(f.chain.state()), read()).await;
    assert_eq!(during, alone);
    for _ in 0..5 {
        for together in futures::future::join_all((0..20).map(|_| read())).await {
            assert_eq!(together, alone);
        }
    }
    f.fixture.shutdown().await;
}
