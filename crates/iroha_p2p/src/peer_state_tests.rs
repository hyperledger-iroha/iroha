// Handshake-state admission tests included from `peer::run::state::tests`.
use super::*;
fn consensus_caps(fingerprint: [u8; 32]) -> ConsensusConfigCaps {
    ConsensusConfigCaps {
        execution_policy_hash: [0xB1; 32],
        nexus_policy_digest: [0xC1; 32],
        native_config_fingerprint: fingerprint,
        host_profiles: crate::HostProfileSet::new([[0xD2; 32]]).expect("one profile"),
    }
}
#[test]
fn peer_admission_compares_canonical_shared_config_fingerprint() {
    let expected = consensus_caps([0xA5; 32]);
    assert!(
        consensus_config_mismatch(&expected, &expected).is_none(),
        "identical canonical admission digests must be accepted",
    );
    let changed = consensus_caps([0x5A; 32]);
    let Some(crate::Error::HandshakeConsensusMismatch { reason: mismatch }) =
        consensus_config_mismatch(&expected, &changed)
    else {
        panic!("different shared v2 config hashes must be rejected");
    };
    assert!(mismatch.contains("native_config_fingerprint mismatch"));
    assert!(mismatch.contains(&hex_bytes(&[0xA5; 32])));
    assert!(mismatch.contains(&hex_bytes(&[0x5A; 32])));
}
