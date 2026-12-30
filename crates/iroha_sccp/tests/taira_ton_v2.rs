//! Bind the compiled testnet verifier to the two retained Parliament decisions.
use iroha_data_model::{
    bridge::SccpNetworkV1,
    governance::types::ProposalKind,
    sccp::governance::SccpGovernanceActionV1::{
        ActivateLightClientProfile, ActivateRevision, InitializeLightClient, RegisterRoute,
    },
};
use iroha_sccp::light_client::{
    SccpLcError, initialize_light_client_with_profiles,
    profile::{COMPILED_CATALOG, SccpLcProfileRefV1},
    state::SccpLcMemoryStateV1,
};
use norito::codec::{decode_adaptive, encode_adaptive};

#[test]
fn taira_ton_v2_selects_only_the_recorded_version_and_rejects_expiry() {
    let registration = include_bytes!(
        "../../iroha_adoption_import/src/taira_parliament/effects/proposal-18071.bin"
    );
    let initialization = include_bytes!(
        "../../iroha_adoption_import/src/taira_parliament/effects/proposal-21669.bin"
    );
    let decode = |bytes: &[u8]| {
        let proposal: ProposalKind = decode_adaptive(bytes).expect("archived decision");
        assert_eq!(encode_adaptive(&proposal), bytes);
        let ProposalKind::SccpRouteGovernance(input) = proposal else {
            panic!("wrong proposal")
        };
        *input.proposal
    };
    let first = decode(registration);
    let second = decode(initialization);
    assert_eq!(first.network_id, second.network_id);
    let [
        ActivateLightClientProfile(v1),
        ActivateLightClientProfile(v2),
        RegisterRoute(route),
    ] = first.actions.as_slice()
    else {
        panic!("unexpected activation sequence")
    };
    let [InitializeLightClient(init), ActivateRevision(_)] = second.actions.as_slice() else {
        panic!("unexpected bootstrap")
    };
    let network = SccpNetworkV1::TonTestnet;
    assert_eq!(
        (v1.network, v1.version, v2.network, v2.version),
        (network, 1, network, 2)
    );
    assert_eq!((route.network, init.network), (network, network));
    let catalog = COMPILED_CATALOG;
    let genesis = catalog.genesis();
    assert_eq!(catalog.profile_hash(network, 1), Some(v1.profile_hash));
    assert_eq!(catalog.profile_hash(network, 2), Some(v2.profile_hash));
    let activation = SccpLcProfileRefV1 {
        version: v2.version,
        profile_hash: v2.profile_hash,
    };
    let selected = genesis.with(network, activation);
    let bootstrap = |revision, time| {
        initialize_light_client_with_profiles(
            &catalog.resolve(&revision).unwrap(),
            &SccpLcMemoryStateV1::new(),
            network,
            init.expected,
            &init.params,
            &init.bootstrap,
            time,
        )
    };
    let time = 1_796_964_541_177;
    let deadline = 1_797_562_755_000;
    assert!(matches!(
        bootstrap(genesis, time),
        Err(SccpLcError::StaleSigningSet {
            set_id: 103_522_129,
            stale_from_ms: 1_796_957_955_000
        })
    ));
    let state = bootstrap(selected, time).expect("V2 at height 21,669");
    assert_eq!(state.sets.len(), 1);
    assert_eq!(state.sets[0].set_id, 103_522_129);
    assert!(bootstrap(selected, deadline - 1).is_ok());
    assert!(matches!(bootstrap(selected, deadline),
        Err(SccpLcError::StaleSigningSet {set_id: 103_522_129, stale_from_ms}) if stale_from_ms == deadline));
}
