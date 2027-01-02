//! Compare deterministic test vectors with the pinned serial implementation.
#![cfg(feature = "prover")]

use fastpq_xmss_receiver::{
    ValidatorKey,
    enrollment::{MAX_ENROLLMENT_THREADS, enrollment_key},
    sign_at_index, verify_at_index,
};

#[test]
fn worker_count_preserves_the_key_cache_and_signatures() {
    for depth in [2, 10, 11, 13, 14] {
        let seed = [depth as u8; 32];
        let expected = ValidatorKey::pruned(&seed, depth).unwrap();
        let public = expected.public_key();
        let last = (1_u32 << depth) - 1;
        let message = [depth as u8; 40];
        for threads in [1, 3, 4] {
            let key = enrollment_key(&seed, depth, threads).unwrap();
            assert_eq!(key.public_key().to_bytes(), public.to_bytes());
            assert_eq!(key.cache_to_bytes(), expected.cache_to_bytes());
            for index in [0, last / 2, last] {
                let signature = sign_at_index(&key, &message, index);
                assert_eq!(
                    signature.to_bytes(),
                    sign_at_index(&expected, &message, index).to_bytes(),
                );
                assert!(verify_at_index(&public, &message, &signature));
            }
        }
    }
}

#[test]
fn rejects_invalid_parameters_before_starting_workers() {
    for (depth, workers) in [(1, 4), (33, 4), (16, 0), (32, MAX_ENROLLMENT_THREADS + 1)] {
        assert!(enrollment_key(&[42; 32], depth, workers).is_err());
    }
}
