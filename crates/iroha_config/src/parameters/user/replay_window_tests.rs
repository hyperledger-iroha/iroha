use super::replay_window_is_covered;

#[test]
fn replay_window_requires_strictly_longer_nonce_retention() {
    assert!(replay_window_is_covered(60, 121));
    assert!(!replay_window_is_covered(60, 120));
    assert!(!replay_window_is_covered(60, 1));
    assert!(!replay_window_is_covered(u64::MAX, u64::MAX));
}
