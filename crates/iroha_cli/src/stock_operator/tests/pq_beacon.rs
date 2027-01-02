//! Exercise real private share delivery, custody recovery, independent voting,
//! publication and wallet replay. Native consensus certificates are fixtures.
use super::*;
use iroha_core::sumeragi::{
    finality::pq::archive::beacon_name,
    pq_beacon::{
        ProposalV1,
        ceremony::{self, storage},
    },
};
use iroha_data_model::sumeragi_finality::pq_beacon::{DealV1, MAX_FREEZE_BYTES, fixture};
use iroha_wallet::stock::StockBeaconVerifierV1;

#[test]
fn encrypted_deals_to_independent_stock_wallet() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(rehearse)
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
}

fn rehearse() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let mut chain = NativeFinalityFixture::start_pq_beacon("stock-operator");
    let network = chain.network_id();
    let Operators {
        policy_path,
        export,
        archive,
        signers,
        mut verifier,
        ..
    } = commission(
        &root,
        chain.genesis().encode_wire()?,
        key(41).public_key(),
        chain.chain_id(),
        SCHEMA,
        chain.genesis_proof(),
        ConsensusMode::Npos,
    )?;
    let pins = commissioning::policy(&policy_path)?;
    let mut spending = StockHistoryV1::new(
        &iroha_fs::read_regular(&policy_path, POLICY_LIMIT)?,
        network,
        None,
    )?;
    let mut reader = StockBeaconVerifierV1::new(
        chain.genesis(),
        network,
        chain.chain_id(),
        chain.genesis_proof().committee.clone(),
        pins.initial_keys.clone(),
    )?;

    // One seat is offline. Each of the remaining three has its own storage
    // and separate keys for recipient custody and the dealer vault.
    let round = chain.pq_beacon_round();
    let keys = fixture::validators();
    let mut stores = Vec::new();
    let mut recipients = Vec::new();
    let mut registrations = Vec::new();
    for (i, key) in keys.iter().take(3).enumerate() {
        stores.push(root.create_child(format!("beacon-{i}"))?);
        let recipient = ceremony::generate_keypair()?;
        registrations.push(ceremony::register(&round, key, &recipient)?);
        recipients.push(recipient);
    }
    let mut deals = Vec::new();
    for (i, store) in stores.iter().enumerate() {
        let vault = ceremony::generate_keypair()?;
        let deliveries = storage::deal(store, &round, &keys[i], &vault, &registrations)?;
        let mut receipts = Vec::new();
        for (seat, delivery) in deliveries.iter().enumerate() {
            let (_, receipt) = storage::receive(
                &stores[seat],
                &round,
                &keys[seat],
                &recipients[seat],
                delivery,
            )?;
            receipts.push(receipt);
        }
        deals.push(DealV1 {
            commitment: deliveries[0].commitment.clone(),
            signature: deliveries[0].signature.clone(),
            receipts,
        });
    }
    let freeze = ProposalV1::new(&round, deals)?;
    let mut native = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let h2 = chain.certify_beacon_freeze(block, freeze.control().as_slice());
    let parent = native.verify(&h2)?;
    let mut producer = freeze.commit(&parent, &archive)?;
    // Recover after the original in-memory deliveries have been dropped.
    for dealer in 0..3 {
        for seat in [2, 0] {
            let retained = storage::restore(
                &stores[seat],
                &round,
                &keys[seat],
                &recipients[seat],
                dealer,
            )?;
            assert!(producer.accept(dealer, retained.release(producer.frozen())?)?);
        }
    }
    let pulse = producer.proposal()?.expect("complete recovery panel");
    let h3 = chain.certify_pq_draw(pulse.control().as_slice());
    let certified = native.verify(&h3)?;
    let draw = pulse.commit(producer.frozen(), &certified, &archive)?;
    let [h4, h5] = chain.certify_pq_boundary(&draw, Some(4));

    for proof in [h2, h3, h4, h5] {
        let height = proof.height();
        let next_keys = (height == 4).then(|| pins.initial_keys.clone());
        let beacon = archive
            .read_optional(beacon_name(height), MAX_FREEZE_BYTES)?
            .map(|mut bytes| std::mem::take(&mut *bytes));
        if height <= 3 {
            assert!(verifier.challenge(&proof, next_keys.as_deref()).is_err());
        }
        let challenge =
            verifier.challenge_with_beacon(&proof, next_keys.as_deref(), beacon.as_deref())?;
        let mut votes = Vec::new();
        for (i, signer) in signers.iter().take(challenge.quorum()).enumerate() {
            votes.push((
                u8::try_from(i)?,
                Signature::try_new(signer.private_key(), challenge.message())?,
            ));
        }
        let decision = PqArchivedDecisionV1 {
            proof,
            next_keys,
            beacon,
            votes,
        };
        decision.verify(&mut verifier)?;
        immutable(
            &archive,
            &format!("decision-{height:020}.norito"),
            &norito::encode_canonical(&decision)?,
        )?;
    }

    let mirror = root.create_child("public")?;
    publication::history(
        &Prefix {
            policy: policy_path,
            export: export.path().to_owned(),
            decision_export: None,
            height: 5,
        },
        mirror.path(),
    )?;
    let served = mirror.open_child(hex::encode(network.as_bytes()))?;
    for h in 1..=5_u64 {
        let wire = served.read(format!("history-{h}.stock"), FRAME_LIMIT + 8)?;
        assert_eq!(wire[..8], h.to_be_bytes());
        let frame = &wire[8..];
        if h == 2 || h == 3 {
            let mut incomplete: StockHistoryPageV1 = decode(frame)?;
            assert!(incomplete.successors[0].beacon.take().is_some());
            let stripped = incomplete.encode_frame()?;
            assert!(reader.advance(&stripped).is_err());
            assert!(spending.advance(&stripped, 5).is_err());
            assert_eq!(reader.height(), h - 1);
            assert_eq!(spending.height(), h - 1);
        }
        assert_eq!(reader.advance(frame)?, h);
        assert_eq!(spending.advance(frame, 5)?, h);
    }
    assert_eq!(reader.last_draw(), Some(draw));
    Ok(())
}
