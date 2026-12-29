use super::{assert_por_runtime_ready, por_runtime_readiness_error};

fn configured_por() -> iroha_config::parameters::actual::SorafsPor {
    let mut config = iroha_config::parameters::actual::SorafsPor {
        enabled: true,
        ..Default::default()
    };
    config.drand.scheme = iroha_crypto::drand::UNCHAINED_G1_RFC9380_SCHEME.to_owned();
    config.drand.chain_hash =
        hex::decode("52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971")
            .expect("chain hash")
            .try_into()
            .expect("32-byte chain hash");
    config.drand.public_key = hex::decode(concat!(
        "83cf0f2896adee7eb8b5f01fcad3912212c437e0073e911fb90022d3e760183c",
        "8c4b450b6a0a6c3ac6a5776a2d1064510d1fec758c921cc22b0e17e63aaf4bcb",
        "5ed66304de9cf809bd274ca73bab4af5a6e9c76a4bc09e76eae8991ef5ece45a"
    ))
    .expect("public key")
    .try_into()
    .expect("96-byte public key");
    config.drand.genesis_time = 1_692_803_367;
    config.drand.period_secs = 3;
    let chain = hex::encode(config.drand.chain_hash);
    config.drand.endpoints = ["api.drand.sh", "api2.drand.sh", "drand.cloudflare.com"]
        .into_iter()
        .map(|host| format!("https://{host}/v2/chains/{chain}"))
        .collect();
    config.drand.quorum = 2;
    config
}

#[test]
fn por_runtime_is_disabled_or_requires_complete_verified_entropy_config() {
    let mut config = iroha_config::parameters::actual::SorafsPor::default();
    assert_eq!(por_runtime_readiness_error(&config), None);

    config.enabled = true;
    assert!(por_runtime_readiness_error(&config).is_some());

    let panic = std::panic::catch_unwind(|| assert_por_runtime_ready(&config))
        .expect_err("enabled incomplete PoR runtime must fail startup");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("readiness panic must carry a message");
    assert!(message.contains("pinned drand"));

    let configured = configured_por();
    assert_eq!(por_runtime_readiness_error(&configured), None);
    assert_por_runtime_ready(&configured);

    let mut missing_key = configured.clone();
    missing_key.drand.public_key = [0; 96];
    assert!(por_runtime_readiness_error(&missing_key).is_some());
    let mut no_quorum = configured.clone();
    no_quorum.drand.quorum = 1;
    assert!(por_runtime_readiness_error(&no_quorum).is_some());
    let mut late_vrf = configured;
    late_vrf.vrf_submission_deadline_secs = late_vrf.epoch_interval_secs;
    assert!(por_runtime_readiness_error(&late_vrf).is_some());
}
