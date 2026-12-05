//! Verify independent ingress signature chunks and return their verdicts in input order.

use iroha_crypto::{Ed25519BatchScratch, Ed25519ParsedPublicKey};
use rayon::prelude::*;
use std::num::NonZeroUsize;

/// A failed chunk reports its first invalid signature, relative to the start of that chunk.
pub(super) fn verify<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    batch_cap: NonZeroUsize,
    pool: Option<&rayon::ThreadPool>,
) -> Vec<Result<(), (usize, String)>> {
    let cap = batch_cap.get();
    let chunks = messages.len().div_ceil(cap);
    let check = |scratch: &mut Ed25519BatchScratch<'a>, index: usize| {
        let start = index * cap;
        let end = start.saturating_add(cap).min(messages.len());
        let messages = &messages[start..end];
        let signatures = &signatures[start..end];
        let public_keys = &public_keys[start..end];
        iroha_crypto::ed25519_verify_batch_preparsed_deterministic_with_scratch(
            messages,
            signatures,
            public_keys,
            scratch,
        )
        .map_err(|err| {
            iroha_crypto::ed25519_first_bad_preparsed_deterministic_with_scratch(
                messages,
                signatures,
                public_keys,
                scratch,
            )
            .unwrap_or_else(|| (0, err.to_string()))
        })
    };
    if let Some(pool) = pool.filter(|_| chunks > 1) {
        // Indexed collection preserves the sender's chunk boundaries and error order.
        return pool.install(|| {
            (0..chunks)
                .into_par_iter()
                .map_init(Ed25519BatchScratch::default, check)
                .collect()
        });
    }
    let mut scratch = Ed25519BatchScratch::default();
    (0..chunks)
        .map(|index| check(&mut scratch, index))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, Signature};

    #[test]
    fn parallel_gossip_matches_sequential_chunks_and_first_bad_indices() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let key = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
        let parsed =
            iroha_crypto::ed25519_parse_public_key(key.public_key().try_to_bytes().unwrap().1)
                .unwrap();
        let values = (0..11u8).map(|n| [n; 32]).collect::<Vec<_>>();
        let signed = values
            .iter()
            .map(|m| Signature::new(key.private_key(), m))
            .collect::<Vec<_>>();
        let messages = values.iter().map(<[_; 32]>::as_slice).collect::<Vec<_>>();
        let keys = vec![parsed; values.len()];
        let mut sigs = signed.iter().map(Signature::payload).collect::<Vec<_>>();
        let cap = NonZeroUsize::new(4).unwrap();
        for n in [0, 1, 4, 5, 11] {
            let results = verify(&messages[..n], &sigs[..n], &keys[..n], cap, Some(&pool));
            assert_eq!(results, vec![Ok(()); n.div_ceil(cap.get())]);
        }
        // Distinct failures in two complete chunks and the short tail.
        for index in [2, 3, 4, 10] {
            sigs[index] = sigs[0];
        }
        let sequential = verify(&messages, &sigs, &keys, cap, None);
        let parallel = verify(&messages, &sigs, &keys, cap, Some(&pool));
        assert_eq!(parallel, sequential);
        assert_eq!(
            parallel
                .into_iter()
                .map(|r| r.unwrap_err().0)
                .collect::<Vec<_>>(),
            [2, 0, 2]
        );
    }
}
