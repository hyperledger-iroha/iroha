#[test]
fn signature_error_maps_inactive_consensus_key_reason() {
    assert_eq!(
        map_sig_err_to_reason(&SignatureVerificationError::InactiveConsensusKey),
        error::BlockRejectionReason::InactiveConsensusKey
    );
}
