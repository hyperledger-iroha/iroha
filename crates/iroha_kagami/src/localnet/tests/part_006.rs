#[test]
fn localnet_defaults_to_permissioned_without_profile_or_perf_preset() {
    let mode = resolve_requested_consensus_mode(None, None);
    assert_eq!(mode, SumeragiConsensusMode::Permissioned);
}

#[test]
fn localnet_perf_profile_keeps_matching_consensus_mode() {
    let mode = resolve_requested_consensus_mode(None, Some(LocalnetPerfProfile::Throughput10kNpos));
    assert_eq!(mode, SumeragiConsensusMode::Npos);
}
