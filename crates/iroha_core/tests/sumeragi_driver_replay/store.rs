//! Compare the original prepared execution with the independently opened Kura journals.

use std::{io, num::NonZeroUsize, sync::Arc, time::Duration};

use iroha_core::{
    execution_attempt::ExecutionAttemptError,
    kura::{BlockIndex, BlockStore, Kura},
    state::{State, StateViewError, World},
    sumeragi::{
        crypto::BlsCrypto,
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_crypto::Hash;
use iroha_data_model::block::SignedBlock;
use iroha_sumeragi::{message::Qc, types::ControlWitness};

fn frame_identity(block: &SignedBlock, wire: &[u8]) -> String {
    let certificate = block.commit_certificate().expect("original certificate");
    let qc: Qc = norito::decode_canonical(certificate.commit_qc()).unwrap();
    format!(
        "{} {} {} {}",
        hex::encode(qc.block_hash.0),
        hex::encode(qc.result.0),
        hex::encode(qc.digest(&BlsCrypto::new()).0),
        hex::encode(Hash::new(wire).as_ref())
    )
}

fn observation(
    stage: &str,
    outcome: &str,
    state: &State,
    kura: &Kura,
    height: usize,
    prepared_wire: Option<&[u8]>,
) -> String {
    let disk = kura.exact_durable_blocks_count().unwrap();
    let block = kura
        .get_block(
            NonZeroUsize::new(height).unwrap(),
            &state.ivm_execution_budget(),
        )
        .unwrap();
    let stored = if disk >= height {
        let block = block.expect("original committed carrier");
        let path = Kura::canonical_storage_path(&kura.store_root());
        let mut reader = BlockStore::open_read_only(path).unwrap();
        let mut index = [BlockIndex::default()];
        reader
            .read_block_indices(u64::try_from(height - 1).unwrap(), &mut index)
            .unwrap();
        let wire = reader.block_bytes(index[0].start, index[0].length).unwrap();
        assert_eq!(
            Some(wire),
            prepared_wire,
            "journal retains the original prepared bytes"
        );
        assert_eq!(wire, block.encode_wire().unwrap());
        frame_identity(&block, wire)
    } else {
        assert!(block.is_none());
        assert!(
            prepared_wire.is_none(),
            "the original height must be durable"
        );
        "- - - -".into()
    };
    format!(
        "{stage} {outcome} {} {} {disk} {stored}",
        state.committed_height(),
        kura.blocks_count()
    )
}

#[test]
fn prepared_frame_survives_refused_append_disk_retry_and_state_publication() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let state = Arc::clone(chain.state());
    let kura = Arc::clone(chain.kura());
    let proposal = chain.proposal(None, Vec::new());
    let body = chain.author_proposal(proposal, ControlWitness::default());
    let height = usize::try_from(body.header().height).unwrap();
    let block_hash = body.hash(&BlsCrypto::new());
    let mut pending = chain.begin_available_proposal(body).unwrap();
    assert!(pending.inspect_staged(|_, _| ()).is_none());
    pending.prepare(Signers::Quorum).unwrap();
    let result = pending.result();
    let (requested, prepared_wire) = pending
        .inspect_staged(|block, original| {
            let qc: Qc =
                norito::decode_canonical(block.commit_certificate().unwrap().commit_qc()).unwrap();
            assert_eq!(&qc, original);
            assert_eq!((qc.block_hash, qc.result), (block_hash, result));
            assert_eq!(qc.height, u64::try_from(height).unwrap());
            let wire = block.encode_wire().unwrap();
            (frame_identity(block, &wire), wire)
        })
        .expect("prepared frame staged for append");
    let mut trace = vec![
        format!("request {height} {requested}"),
        observation("start", "observe", &state, &kura, height, None),
    ];

    // Keep the original worker and prepared frame. This physical writer prevents
    // the store's historical schedule reader from authorizing the first append.
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let blocked = state.lane_manifests.write();
        let original = state.lane_manifests.try_read_or_wait().err().unwrap();
        let pending = &mut pending;
        scope.spawn(move || tx.send(pending.append_prepared()).unwrap());
        let attempt = rx.recv_timeout(Duration::from_secs(120));
        drop(blocked);
        let Err(ExecutionAttemptError::Rejected(error)) =
            attempt.expect("append returns while blocked")
        else {
            panic!("expected the original schedule reader refusal")
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(
            matches!(error.get_ref().and_then(|cause| cause.downcast_ref::<StateViewError>()),
            Some(StateViewError::Busy(wait)) if wait == &original)
        );
    });
    trace.push(observation(
        "refused",
        "stateViewBusy",
        &state,
        &kura,
        height,
        None,
    ));
    pending.append_prepared().unwrap();
    let original = Some(prepared_wire.as_slice());
    assert_eq!(state.committed_height(), height - 1);
    trace.push(observation("stored", "ok", &state, &kura, height, original));
    pending.append_prepared().unwrap();
    trace.push(observation("retry", "ok", &state, &kura, height, original));
    let published = pending.publish(Signers::Quorum).unwrap();
    assert_eq!(published.height(), u64::try_from(height).unwrap());
    assert_eq!(
        (published.core_hash(), published.result()),
        (block_hash, result)
    );
    assert_eq!(published.block().encode_wire().unwrap(), prepared_wire);
    assert_eq!(state.committed_height(), height);
    trace.push(observation(
        "published",
        "ok",
        &state,
        &kura,
        height,
        original,
    ));
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_STORE_TRACE") {
        std::fs::write(path, trace.join("\n") + "\n").unwrap();
    }
}
