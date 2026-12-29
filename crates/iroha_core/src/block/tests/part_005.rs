#[test]
fn sumeragi_parameters_are_accessible() {
    let params = iroha_data_model::parameter::Parameters::default();
    let _ = params.sumeragi().max_clock_drift();
}

#[cfg(feature = "bls")]
#[test]
fn verify_validator_signatures_accepts_bls_normal() {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::prelude::PeerId;

    use crate::sumeragi::network_topology::Topology;

    // 3 BLS peers
    let kp0 = KeyPair::try_from_seed(b"seed0".to_vec(), Algorithm::BlsNormal)
        .expect("test BLS validator keypair should be valid");
    let kp1 = KeyPair::try_from_seed(b"seed1".to_vec(), Algorithm::BlsNormal)
        .expect("test BLS validator keypair should be valid");
    let kp2 = KeyPair::try_from_seed(b"seed2".to_vec(), Algorithm::BlsNormal)
        .expect("test BLS validator keypair should be valid");
    let peers = vec![
        PeerId::new(kp0.public_key().clone()),
        PeerId::new(kp1.public_key().clone()),
        PeerId::new(kp2.public_key().clone()),
    ];
    let topology = Topology::new(peers);

    // Build SignedBlock signed by all
    let unverified_block = BlockBuilder::new(vec![dummy_accepted_transaction()])
        .chain(0, None)
        .sign(kp0.private_key())
        .unpack(|_| {});
    let mut vb = ValidBlock::new_unverified_for_tests(unverified_block.into());
    vb.sign(&kp1, &topology);
    vb.sign(&kp2, &topology);
    // Commit succeeds under BLS-normal uniform validators
    assert!(vb.commit(&topology).unpack(|_| {}).is_ok());
}
