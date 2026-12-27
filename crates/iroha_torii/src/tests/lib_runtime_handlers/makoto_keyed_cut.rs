// Compiled inside the stock Torii HTTP fixture. The external client is the checked-native Makoto peer.
use std::{io::Write as _, path::Path as FsPath};

use iroha_data_model::sumeragi_finality::{
    FinalityValidator as ReaderValidator, KeyedStateRowsV1, SelectedStateSchemaV1,
    SumeragiFinalityVerifier as ReaderVerifier, authenticated_genesis, core_epoch,
    keyed_state::StateKeyV1,
};
use iroha_sumeragi::{
    availability::RowBytes,
    message::{PayloadChunk, PayloadManifest, SyncEntry, SyncResponse, WireMessage},
};

fn write_reader_seed(dir: &FsPath, bytes: &[u8]) -> std::io::Result<()> {
    let mut seed = iroha_fs::RetainedFile::create_new_private(dir.join("reader.seed"))?;
    seed.file_mut().write_all(bytes)?;
    seed.seal()?;
    Ok(())
}

#[test]
fn makoto_reader_seed_is_private_and_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    write_reader_seed(root.path(), &[7; 32]).unwrap();
    assert!(write_reader_seed(root.path(), &[9; 32]).is_err());
    let original = iroha_fs::read_private(root.path().join("reader.seed"), 32).unwrap();
    assert_eq!(original.as_slice(), &[7; 32]);
}

fn write_cut(dir: &FsPath, fixture: &PoolProofFixture) {
    let chain = &fixture.chain;
    let get_proof = |height| {
        iroha_core::sumeragi::finality::build_proof(&chain.state().view(), height).unwrap()
    };
    let validators: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, pop)| ReaderValidator {
            public_key: peer.public_key().clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    let mut verifier =
        ReaderVerifier::new(chain.genesis(), "ironwood-http-cut", validators.clone()).unwrap();
    let genesis = verifier.verify(&get_proof(1)).unwrap();
    let proof = get_proof(2);
    let certified = verifier.verify(&proof).unwrap();
    assert_eq!(certified.height(), 2);
    assert_eq!(
        certified.root_scope(),
        iroha_data_model::block::consensus::SumeragiRootScope::Global
    );
    let (epoch, scope) = authenticated_genesis(chain.genesis()).unwrap().into_parts();
    assert_eq!(scope, certified.root_scope());
    let core = core_epoch(&epoch).unwrap();
    let id = core.id;
    let layout = epoch.da_layout;
    let roster:Vec<_> = validators.iter().map(|v| norito::json!({
        "key": (hex::encode(v.public_key.to_bytes().1)), "pop": (hex::encode(&v.proof_of_possession))
    })).collect();
    let checkpoint = norito::json!({
        "height": 1u64, "block_hash": (hex::encode(genesis.core_hash().as_bytes())),
        "execution_result": (hex::encode(genesis.result().as_bytes())), "instance": (hex::encode(verifier.instance().as_bytes())),
        "epochs": [{"epoch":(id.epoch),"context":(hex::encode(id.context.as_bytes())),"first":2u64,
            "last":(epoch.authorization.last_height),"layout":{"chunk_size":(layout.chunk_size_bytes),
            "data_shards":(layout.data_shards),"parity_shards":(layout.parity_shards),"max_payload":(layout.max_payload_size_bytes),
            "max_chunks":(layout.max_chunk_count)},"roster":(roster.clone())}]
    });
    std::fs::write(
        dir.join("checkpoint.json"),
        norito::json::to_json(&checkpoint).unwrap(),
    )
    .unwrap();
    let tip = norito::json!({
        "height": 2u64, "block_hash": (hex::encode(certified.core_hash().as_bytes())),
        "iroha_block_hash": (hex::encode(certified.header().hash().as_ref())),
        "execution_result": (hex::encode(certified.result().as_bytes())), "instance": (hex::encode(verifier.instance().as_bytes())),
        "genesis_hash": (hex::encode(chain.genesis().hash().as_ref())), "chain_id_hex": (hex::encode(b"ironwood-http-cut")),
        "epochs": [{"epoch":(id.epoch),"context":(hex::encode(id.context.as_bytes())),"first":3u64,
            "last":(epoch.authorization.last_height),"layout":{"chunk_size":(layout.chunk_size_bytes),
            "data_shards":(layout.data_shards),"parity_shards":(layout.parity_shards),"max_payload":(layout.max_payload_size_bytes),
            "max_chunks":(layout.max_chunk_count)},"roster":roster}]
    });
    std::fs::write(
        dir.join("late-checkpoint.json"),
        norito::json::to_json(&tip).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("genesis.nrt"),
        chain.genesis().encode_wire().unwrap(),
    )
    .unwrap();
    std::fs::write(dir.join("certified.wire"), &proof.block_wire).unwrap();
    let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire).unwrap();
    let certificate = block.commit_certificate().unwrap();
    let manifest = PayloadManifest {
        header: norito::decode_canonical(certificate.consensus_header()).unwrap(),
        availability: norito::decode_canonical(certificate.availability()).unwrap(),
    };
    let entry = SyncEntry {
        manifest,
        commit_qc: norito::decode_canonical(certificate.commit_qc()).unwrap(),
    };
    let mut history = Vec::new();
    let push = |history: &mut Vec<u8>, msg: WireMessage| {
        let n = msg.encode().unwrap();
        history.extend_from_slice(&u32::try_from(n.len()).unwrap().to_le_bytes());
        history.extend_from_slice(&n);
    };
    let instance = entry.manifest.header.instance;
    push(
        &mut history,
        WireMessage::SyncResponse(SyncResponse {
            instance,
            blocks: vec![entry.clone()],
        }),
    );
    let mut payload = Vec::new();
    block.write_resultless_proposal_wire(&mut payload).unwrap();
    assert_eq!(payload.len(), entry.manifest.header.payload_len as usize);
    let shape = core.da_layout.shape(payload.len() as u64).unwrap();
    let mut codeword = vec![0; shape.encoded_bytes()];
    shape
        .encode_into(
            &payload,
            &mut codeword,
            &mut vec![0; shape.workspace_words()],
        )
        .unwrap();
    for index in 0..shape.chunk_count() {
        let offsets = shape.chunk_range(index).unwrap();
        push(
            &mut history,
            WireMessage::PayloadChunk(PayloadChunk {
                instance,
                height: 2,
                block_hash: entry.commit_qc.block_hash,
                index: u32::try_from(index).unwrap(),
                bytes: RowBytes::from_untrusted(codeword[offsets].to_vec()).unwrap(),
            }),
        );
    }
    history.extend_from_slice(&payload);
    std::fs::create_dir(dir.join("history")).unwrap();
    std::fs::write(dir.join("history/00000000000000000002.sync"), history).unwrap();
    let reader = &iroha_test_samples::ALICE_KEYPAIR;
    let (algorithm, bytes) = reader.private_key().to_bytes();
    assert_eq!(algorithm, iroha_crypto::Algorithm::Ed25519);
    write_reader_seed(dir, &bytes).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "checked-native Makoto CLI cross-implementation fixture"]
async fn native_makoto_lookup_uses_the_certified_keyed_cut_and_stock_torii() {
    let fixture = configured_pool_proof_fixture(true, |cfg| {
        cfg.torii.max_content_len = 64_000_000u64.into();
        cfg.torii.query_fanout_max_working_set_bytes = 768_000_000u64.into();
        cfg.torii.query_fanout_max_retained_bytes = 2_048_000_000u64.into();
    });
    let root = tempfile::tempdir().unwrap();
    let directory = root.path();
    write_cut(directory, &fixture);
    let catalog = iroha_core::runtime::release_catalog().unwrap();
    let view = fixture.chain.state().view();
    let selection = view.world().runtime_selection().clone();
    let schema = SelectedStateSchemaV1::from_selection(&selection, &catalog.definitions).unwrap();
    let definitions: Vec<_> = selection
        .installed_storage
        .iter()
        .map(|id| catalog.definitions.get(id).unwrap().clone())
        .collect();
    let bundle = norito::encode_canonical(&(selection, definitions)).unwrap();
    let exported = SelectedStateSchemaV1::from_bundle(&bundle, schema.digest()).unwrap();
    assert_eq!(exported.canonical_bytes(), schema.canonical_bytes());
    std::fs::write(directory.join("schema.pin"), schema.digest()).unwrap();
    std::fs::write(directory.join("schema.bundle.nrt"), &bundle).unwrap();
    drop(view);
    let profile = iroha_data_model::runtime::keyed_state::profile_id().0;
    let mut pair = profile.to_vec();
    pair.extend_from_slice(&schema.digest());
    std::fs::write(directory.join("selection"), pair).unwrap();
    std::fs::write(directory.join("directory"), schema.canonical_bytes()).unwrap();
    let payer = iroha_test_samples::ALICE_ID.clone();
    let absent = iroha_data_model::account::AccountId::new(
        iroha_crypto::KeyPair::from_seed(vec![0x51; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let mut batch = Vec::new();
    for (file, id, present) in [("member", payer, true), ("absent", absent, false)] {
        let position = StateKeyV1 {
            table: "world.accounts".into(),
            key: norito::codec::encode_adaptive(&id),
        };
        let (reply, _): (KeyedStateRowsV1, _) = fixture.rows(std::slice::from_ref(&position)).await;
        reply
            .verify(
                &fixture.verified(),
                &schema,
                std::slice::from_ref(&position),
            )
            .unwrap();
        assert_eq!(reply.rows[0].value.is_some(), present);
        std::fs::write(directory.join(format!("{file}.key")), &position.key).unwrap();
        std::fs::write(
            directory.join(format!("{file}.reference")),
            norito::encode_canonical(&reply).unwrap(),
        )
        .unwrap();
        batch.push(position);
        if let Some(value) = &reply.rows[0].value {
            std::fs::write(directory.join("member.value"), value).unwrap();
        }
    }
    for seed in 1..=30u8 {
        let id = iroha_data_model::account::AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![seed; 33], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        batch.push(StateKeyV1 {
            table: "world.accounts".into(),
            key: norito::codec::encode_adaptive(&id),
        });
    }
    batch.sort_by(|a, b| (&a.table, &a.key).cmp(&(&b.table, &b.key)));
    let (original, _) = fixture.rows(&batch).await;
    let verified = fixture.verified();
    original.verify(&verified, &schema, &batch).unwrap();
    assert_eq!(
        original.rows.iter().filter(|r| r.value.is_some()).count(),
        1
    );
    let mut reordered = batch.clone();
    reordered.swap(0, 1);
    assert!(original.verify(&verified, &schema, &reordered).is_err());
    assert!(original.verify(&verified, &schema, &batch[..31]).is_err());
    let mut swapped = original.clone();
    swapped.rows.swap(30, 31);
    assert!(swapped.verify(&verified, &schema, &batch).is_err());
    for (i, pos) in batch.iter().enumerate() {
        std::fs::write(directory.join(format!("batch-{i:02}.key")), &pos.key).unwrap();
    }
    std::fs::write(
        directory.join("batch.reference"),
        norito::encode_canonical(&original).unwrap(),
    )
    .unwrap();
    std::fs::write(
        directory.join("batch-swapped.reference"),
        norito::encode_canonical(&swapped).unwrap(),
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let router = fixture.fixture.router.router();
    let serve = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .await
        .unwrap();
    });
    let binary = std::env::var_os("MAKOTO_KEYED_PEER_BIN")
        .expect("set MAKOTO_KEYED_PEER_BIN to the native iroha3_peer binary");
    let driver = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/interop/makoto/check_keyed_cut.py");
    let path = directory.to_owned();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new("python3")
            .arg("-B")
            .arg(driver)
            .arg(binary)
            .arg(path)
            .arg(format!("http://{address}"))
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    serve.await.unwrap();
    fixture.fixture.shutdown().await;
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{}", String::from_utf8_lossy(&output.stdout));
}
