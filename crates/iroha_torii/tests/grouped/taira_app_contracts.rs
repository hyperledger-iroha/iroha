//! Production Torii public contract, onboarding and faucet contracts exercised before Taira release builds.
#[path = "../../src/build_identity_test_fixture.rs"]
mod build_identity_test_fixture;
#[path = "../fixtures.rs"]
mod fixtures;

#[path = "../accounts_faucet.rs"]
mod accounts_faucet;
#[path = "../accounts_onboard.rs"]
mod accounts_onboard;
#[path = "../contracts_call_integration.rs"]
mod contracts_call_integration;

// Multiple onboarding routers can remain live together, including two for the
// same network. Give each one its own DA replay journal and SoraFS stores.
fn account_router_config() -> (iroha_config::parameters::actual::Root, tempfile::TempDir) {
    let mut cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let data_dir = tempfile::tempdir().expect("isolated account router persistence");
    cfg.torii.data_dir = data_dir
        .path()
        .canonicalize()
        .expect("canonical fixture directory");
    cfg.torii.sorafs_storage.data_dir = cfg.torii.data_dir.join("sorafs");
    cfg.torii.sorafs_discovery.replay_checkpoint_path =
        cfg.torii.data_dir.join("provider-replay.to");
    cfg.torii.da_ingest.replay_cache_store_dir = cfg.torii.data_dir.join("da-replay");
    cfg.torii.da_ingest.manifest_store_dir = cfg.torii.data_dir.join("da-manifests");
    cfg.torii.sorafs_gc.state_dir = Some(cfg.torii.sorafs_storage.data_dir.join("gc"));
    cfg.torii.sorafs_por.state_dir = cfg.torii.sorafs_storage.data_dir.join("por");
    cfg.torii.sorafs_por.drand.state_path = cfg
        .torii
        .sorafs_por
        .state_dir
        .join(iroha_config::parameters::defaults::sorafs::por::DRAND_STATE_FILE);
    cfg.torii.sorafs_por.vrf_state_path = cfg
        .torii
        .sorafs_por
        .state_dir
        .join(iroha_config::parameters::defaults::sorafs::por::VRF_STATE_FILE);
    (cfg, data_dir)
}

#[test]
fn account_routers_keep_replay_journals_under_separate_roots() {
    let (first, first_root) = account_router_config();
    let (second, second_root) = account_router_config();
    for (config, root) in [(&first, &first_root), (&second, &second_root)] {
        let root = root.path().canonicalize().unwrap();
        assert!(
            config
                .torii
                .da_ingest
                .replay_cache_store_dir
                .starts_with(&root)
        );
        assert!(config.torii.da_ingest.manifest_store_dir.starts_with(&root));
        assert!(config.torii.sorafs_storage.data_dir.starts_with(&root));
    }
    assert_ne!(
        first.torii.da_ingest.replay_cache_store_dir,
        second.torii.da_ingest.replay_cache_store_dir
    );
}
