//! Compare retained fee-asset lookup and release with the ordered admission quote.

use super::*;

#[test]
fn retained_fee_asset_queries_match_the_ordered_quote() {
    use iroha_model_base::domain::DomainId;

    let beneficiary = AccountId::new(
        iroha_crypto::KeyPair::try_from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    );
    let domain = DomainId::try_new("fees", "universal").unwrap();
    let source = |name: &str| {
        FeeReservationAssetSource::Authority(AssetId::of(
            AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap()),
            beneficiary.clone(),
        ))
    };
    let all = [
        (source("three"), Quantity::from(3_u32)),
        (source("one"), Quantity::one()),
        (source("zero"), Quantity::zero()),
    ];
    let hash = EntrypointHash::from_untyped_unchecked(Hash::new(b"original fee assets"));
    for len in 0..=all.len() {
        let ordered: BTreeMap<_, _> = all[..len].iter().cloned().collect();
        let reservation = FeeAdmissionReservation {
            program_revision: None,
            beneficiary: beneficiary.clone(),
            asset_charges: ordered.clone(),
            asset_remaining: ordered.clone(),
            window_charges: BTreeMap::new(),
            window_remaining: BTreeMap::new(),
            relay_lease_charges: BTreeMap::new(),
            relay_lease_remaining: BTreeMap::new(),
        };
        let mut store = FeeAdmissionReservationStore::default();
        store.reserve(hash, reservation).unwrap();
        let hold = &store.live_by_entrypoint[&hash];
        assert!(
            hold.asset_charges
                .iter()
                .map(|(key, value)| (key, value))
                .eq(ordered.iter())
        );
        for (key, _) in &all {
            assert_eq!(hold.asset_charge(key), ordered.get(key));
        }
        assert!(hold.asset_charge(&source("missing")).is_none());
        store.release(&hash);
        assert!(store.live_by_entrypoint.is_empty());
        assert!(store.assets.0.is_empty());
    }
}
