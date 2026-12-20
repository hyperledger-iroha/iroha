//! A newly elected publisher starts at the original genesis and observes every
//! historical decision. Its first permitted execution vote is the first block
//! certified by the incoming native generation.
use super::*;
use crate::sumeragi::finality::{
    build_proof,
    pq::{PqFinalitySignerV1, publisher::PqFinalityPublisherV1},
};
use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::pq::SumeragiPqVerifierV1;
use std::collections::BTreeMap;

pub(super) fn observe_handoff(
    source: &CertifiedTestChain,
    restart: &CertifiedTestChain,
    archive: &PrivateDirectory,
    replacement: &[KeyPair],
) {
    let root = tempfile::tempdir().unwrap();
    let source_view = source.state().view();
    let replay_view = restart.state().view();
    let genesis = build_proof(&replay_view, 1).unwrap();
    let original: Vec<_> = (0x20..0x24).map(key).collect();
    let incoming: Vec<_> = (0x30..0x34).map(key).collect();
    let assignment = |keys: &[KeyPair]| {
        keys.iter()
            .map(|k| k.public_key().clone())
            .collect::<Vec<_>>()
    };
    let initial = assignment(&original);
    let elected = assignment(&incoming);
    let mut verifier = SumeragiPqVerifierV1::new(
        restart.genesis(),
        restart.network_id(),
        replay_view.chain_id().as_ref(),
        genesis.committee.clone(),
        initial.clone(),
    )
    .unwrap();
    verifier.require_native_mldsa_without_bls_beacon().unwrap();
    verifier.verify_genesis(&genesis).unwrap();

    let enroll = |name: String, voter: &PublicKey, execution: &KeyPair| {
        PqFinalitySignerV1::create_for_validator(
            &root.path().join(name),
            source.network_id(),
            voter,
            execution.clone(),
        )
        .unwrap()
    };
    let old_signers: Vec<_> = (0..3)
        .map(|slot| {
            enroll(
                format!("incumbent-{slot}"),
                &genesis.committee[slot].public_key,
                &original[slot],
            )
        })
        .collect();
    let mut next_signers: Vec<_> = (0..3)
        .map(|slot| {
            enroll(
                format!("incoming-{slot}"),
                replacement[slot].public_key(),
                &incoming[slot],
            )
        })
        .collect();
    let origin = verifier.clone();
    let approved = assignment(replacement)
        .into_iter()
        .zip(elected.iter().cloned())
        .collect::<Vec<_>>();
    let reserved = || {
        genesis
            .committee
            .iter()
            .map(|v| v.public_key.clone())
            .collect::<Vec<_>>()
    };
    let install = |directory: &PrivateDirectory, entries: &[u64]| {
        let plan = entries
            .iter()
            .map(|&h| (h, approved.clone()))
            .collect::<BTreeMap<_, _>>();
        directory
            .write_atomic(
                "transitions.norito",
                &norito::encode_canonical(&plan).unwrap(),
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
    };
    // A proposed replacement does not win the first draw. A pre-provisioned
    // incoming publisher must retain the incumbent keys at this height.
    let early = PrivateDirectory::open_or_create(root.path().join("early")).unwrap();
    install(&early, &[EPOCH, FIRST - 1]);
    let mut publisher = PqFinalityPublisherV1::new(
        next_signers.pop().unwrap(),
        verifier.clone(),
        BTreeMap::from([(EPOCH, elected.clone()), (FIRST - 1, elected.clone())]),
    )
    .unwrap()
    .with_live_transitions(early.retain().unwrap(), reserved(), 3)
    .unwrap();
    assert_eq!(publisher.minimum_vote_replicas(), 3);

    // A fourth incumbent is online before the successor assignment exists.
    // It must pause at the certified replacement until its operator installs
    // the exact assignment, and then follow the incoming seats as an observer.
    let plans = PrivateDirectory::open_or_create(root.path().join("approved")).unwrap();
    let fourth = enroll(
        "incumbent-3".into(),
        &genesis.committee[3].public_key,
        &original[3],
    );
    let mut outgoing = PqFinalityPublisherV1::new(fourth, verifier.clone(), BTreeMap::new())
        .unwrap()
        .with_live_transitions(
            plans.retain().unwrap(),
            genesis
                .committee
                .iter()
                .map(|v| v.public_key.clone())
                .collect(),
            3,
        )
        .unwrap();

    let mut history = Vec::new();
    let mut last_incumbent_vote = None;
    for height in 2..=LAST {
        let beacon = archive
            .read_optional(beacon_name(height), MAX_FREEZE_BYTES)
            .unwrap()
            .map(|frame| frame.to_vec());
        assert_eq!(
            beacon.is_some(),
            matches!(height, 4 | 5 | 10 | 11 | 16 | 17)
        );
        let next = match height {
            EPOCH => Some(initial.as_slice()),
            h if h == FIRST - 1 || h == LAST => Some(elected.as_slice()),
            _ => None,
        };
        let signers = if height >= FIRST {
            &next_signers
        } else {
            &old_signers
        };
        let mut frames = signers
            .iter()
            .map(|signer| {
                signer
                    .sign_frame_with_beacon(&source_view, &verifier, next, beacon.as_deref())
                    .unwrap()
                    .1
            })
            .collect::<Vec<_>>();
        if height == FIRST - 1 {
            last_incumbent_vote = Some(frames[0].clone());
        } else if height == FIRST {
            assert!(
                old_signers[0]
                    .sign_frame(&source_view, &verifier, None)
                    .is_err()
            );
            frames.insert(0, last_incumbent_vote.take().unwrap());
        }
        let votes = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let step = publisher
            .step_with_beacon(&replay_view, &votes, beacon.clone())
            .unwrap();
        assert_eq!(step.height, height);
        assert_eq!(step.local_frame.is_some(), height >= FIRST);
        assert_eq!(step.rejected, usize::from(height == FIRST));
        if height == FIRST - 1 {
            for _ in 0..2 {
                let waiting = outgoing
                    .step_with_beacon(&source_view, &votes, beacon.clone())
                    .unwrap();
                assert!(waiting.local_frame.is_none() && waiting.finalized.is_none());
                assert_eq!(outgoing.next_height(), Some(height));
            }
            install(&plans, &[height]);
        }
        let mut remote = votes;
        if let Some(frame) = step.local_frame.as_deref() {
            remote.push(frame);
        }
        let live = outgoing
            .step_with_beacon(&source_view, &remote, beacon.clone())
            .unwrap();
        assert_eq!(live.local_frame.is_some(), height < FIRST);
        history.push((
            remote.iter().map(|f| f.to_vec()).collect::<Vec<_>>(),
            beacon.clone(),
        ));
        let previous = live.finalized.unwrap();
        assert_eq!(previous.next_keys.as_deref(), next);
        let decision = step.finalized.unwrap();
        assert_eq!(previous.block.result(), decision.block.result());
        assert_eq!(decision.next_keys.as_deref(), next);
        assert_eq!(decision.beacon, beacon);
        let block = verifier
            .verify_with_beacon(
                &decision.proof,
                decision.next_keys.as_deref(),
                &decision.votes,
                decision.beacon.as_deref(),
            )
            .unwrap();
        assert_eq!(block.result(), source.committed(height).result());
        assert_eq!(
            verifier.keys(),
            if height >= FIRST {
                elected.as_slice()
            } else {
                initial.as_slice()
            }
        );
    }
    assert_eq!(outgoing.next_height(), Some(LAST + 1));
    assert_eq!(publisher.next_height(), Some(LAST + 1));
    drop(outgoing);
    drop(publisher);

    // Reopen both original signing records. Each publisher must rebuild
    // from H1 using just the retained public transcript, its local approval
    // and its own custody. Only the last durable intent may be retried.
    for (path, native, execution, directory, last, plan) in [
        (
            "incumbent-3",
            &genesis.committee[3].public_key,
            &original[3],
            &plans,
            FIRST - 1,
            BTreeMap::from([(FIRST - 1, elected.clone())]),
        ),
        (
            "incoming-2",
            replacement[2].public_key(),
            &incoming[2],
            &early,
            LAST,
            BTreeMap::from([(EPOCH, elected.clone()), (FIRST - 1, elected.clone())]),
        ),
    ] {
        let identity = crate::sumeragi::node::NodeIdentity {
            node_id: PeerId::new(native.clone()),
            config_fingerprint: iroha_crypto::Hash::new(b"cold PQ execution recovery"),
        };
        let signer =
            PqFinalitySignerV1::open(&root.path().join(path), &identity, execution.clone())
                .unwrap();
        let mut resumed = PqFinalityPublisherV1::new(signer, origin.clone(), plan)
            .unwrap()
            .with_live_transitions(directory.retain().unwrap(), reserved(), 3)
            .unwrap();
        for (frames, beacon) in &history {
            let votes = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
            let step = resumed
                .step_with_beacon(&replay_view, &votes, beacon.clone())
                .unwrap();
            assert_eq!(step.local_frame.is_some(), step.height == last);
            assert_eq!(
                step.finalized.unwrap().block.result(),
                source.committed(step.height).result()
            );
        }
        assert_eq!(resumed.next_height(), Some(LAST + 1));
    }
}
