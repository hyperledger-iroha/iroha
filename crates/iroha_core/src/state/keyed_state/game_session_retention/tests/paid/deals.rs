//! Three independent custodians of a four-seat round. Seat three stays offline.

use crate::sumeragi::pq_beacon::{
    ProducerV1, ProposalV1, PulseProposalV1,
    ceremony::{self, DeliveryV1, RecipientV1, storage},
};
use iroha_data_model::sumeragi_finality::{
    VerifiedSumeragiBlock,
    pq_beacon::{DealV1, RoundV1, fixture},
};
use iroha_fs::PrivateDirectory;
use soranet_pq::MlKemKeyPair;

pub(super) struct Deals {
    stores: [PrivateDirectory; 3],
    recipients: [MlKemKeyPair; 3],
    proposal: ProposalV1,
}

impl Deals {
    pub(super) fn new(root: &PrivateDirectory, round: &RoundV1) -> Self {
        let keys = fixture::validators();
        assert_eq!(round.quorum(), 3);
        assert!(
            round
                .keys()
                .iter()
                .eq(keys.iter().map(|key| key.public_key()))
        );
        let stores: [_; 3] = std::array::from_fn(|seat| {
            root.create_child(format!("custody-{}-{seat}", round.boundary()))
                .unwrap()
        });
        let recipients: [_; 3] = std::array::from_fn(|_| ceremony::generate_keypair().unwrap());
        let registrations = recipients
            .iter()
            .zip(&keys)
            .map(|(recipient, key)| {
                let signed = ceremony::register(round, key, recipient).unwrap();
                RecipientV1::decode(&norito::encode_canonical(&signed).unwrap()).unwrap()
            })
            .collect::<Vec<_>>();
        let mut deals = Vec::new();
        for (dealer, store) in stores.iter().enumerate() {
            // Encrypted dealer vaults and recipient envelopes use separate keys.
            let vault = ceremony::generate_keypair().unwrap();
            let deliveries =
                storage::deal(store, round, &keys[dealer], &vault, &registrations).unwrap();
            let mut receipts = Vec::new();
            for delivery in &deliveries {
                let wire = norito::encode_canonical(delivery).unwrap();
                let received = DeliveryV1::decode(&wire).unwrap();
                let seat = usize::from(received.recipient.seat);
                let (_, receipt) = storage::receive(
                    &stores[seat],
                    round,
                    &keys[seat],
                    &recipients[seat],
                    &received,
                )
                .unwrap();
                receipts.push(receipt);
            }
            deals.push(DealV1 {
                commitment: deliveries[0].commitment.clone(),
                signature: deliveries[0].signature.clone(),
                receipts,
            });
        }
        Self {
            stores,
            recipients,
            proposal: ProposalV1::new(round, deals).unwrap(),
        }
    }

    pub(super) fn proposal(&self) -> &ProposalV1 {
        &self.proposal
    }

    pub(super) fn open(
        &self,
        parent: &VerifiedSumeragiBlock,
        archive: &PrivateDirectory,
    ) -> (ProducerV1, PulseProposalV1) {
        let round = RoundV1::from_parent(parent).unwrap();
        let mut producer = self.proposal.commit(parent, archive).unwrap();
        let keys = fixture::validators();
        // Reopen only encrypted deliveries from disk. Two receipt holders
        // suffice for each dealer even after all in-memory rows were dropped.
        for dealer in [2, 0, 1] {
            for seat in [2, 0] {
                assert!(producer.outcome().unwrap().is_none());
                let custody = storage::restore(
                    &self.stores[seat],
                    &round,
                    &keys[seat],
                    &self.recipients[seat],
                    dealer,
                )
                .unwrap();
                let row = custody.release(producer.frozen()).unwrap();
                assert!(producer.accept(dealer, row).unwrap());
            }
        }
        let pulse = producer
            .proposal()
            .unwrap()
            .expect("complete recovery panel");
        (producer, pulse)
    }
}
