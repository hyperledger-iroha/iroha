#[test]
fn private_profile_rejects_public_taira_before_writing() {
    let temp = crate::sora_network::localnet_test_helpers::private_tempdir()
        .expect("create private output parent");
    let opts = NetworkOptions {
        sora_profile: SoraProfile::Dataspace,
        peers: NonZeroU16::new(4).expect("non-zero"),
        seed: None,
        bind_host: DEFAULT_PUBLIC_HOST.to_owned(),
        public_host: DEFAULT_PUBLIC_HOST.to_owned(),
        base_api_port: 29_080,
        base_p2p_port: 33_337,
        out_dir: temp.path().join("restricted"),
        block_cadence_ms: None,
    };
    let error = generate_network_with_chain(
        &opts,
        &mut BufWriter::new(Vec::new()),
        Some(PUBLIC_TAIRA_CHAIN_ID),
        None,
    )
    .expect_err("the local restricted data space must not become public Taira allocation");
    assert!(error.to_string().contains("Nexus Sora profile"));
    assert!(!opts.out_dir.exists());
}
