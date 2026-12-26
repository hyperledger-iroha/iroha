//! Verify independent ingress signature chunks and return their verdicts in input order.

use iroha_crypto::{Ed25519BatchScratch, Ed25519EquationEvidence, Ed25519ParsedPublicKey};
use rayon::prelude::*;
use std::num::NonZeroUsize;

/// One chunk's batch verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkVerdict {
    /// Every equation of the chunk holds.
    Verified,
    /// The equation at this position, relative to the start of the chunk, is the chunk's first
    /// failing equation; the detail is its verifier's.
    Failed(usize, String),
    /// The batch did not finish and no individual check established a failing equation (a
    /// local refusal, such as a scratch allocation): no member has a verdict, and each is
    /// verified on its own (review round 3A, A1).
    Unverified,
}

/// A failed chunk reports its first invalid signature, relative to the start of that chunk.
pub(super) fn verify<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    batch_cap: NonZeroUsize,
    pool: Option<&rayon::ThreadPool>,
    issue: Option<&(dyn Fn(usize) -> Option<Ed25519EquationEvidence> + Sync)>,
) -> Vec<ChunkVerdict> {
    let cap = batch_cap.get();
    let chunks = messages.len().div_ceil(cap);
    // Caller-local accounting scopes cannot cross a thread handoff. They use
    // the original verification path and never publish optional local evidence.
    let issue = issue.filter(|_| {
        !norito::core::decode_limits_active() && !norito::core::encode_work_accounting_active()
    });
    let new_scratch = || (Ed25519BatchScratch::default(), Vec::new());
    let check = |(scratch, proofs): &mut (Ed25519BatchScratch<'a>, Vec<_>), index: usize| {
        let start = index * cap;
        let end = start.saturating_add(cap).min(messages.len());
        let messages = &messages[start..end];
        let signatures = &signatures[start..end];
        let public_keys = &public_keys[start..end];
        proofs.clear();
        let verified = if let Some(issue) = issue
            && proofs.try_reserve_exact(messages.len()).is_ok()
        {
            proofs.extend((start..end).map(issue));
            iroha_crypto::ed25519_verify_batch_with_equation_evidence(
                messages,
                signatures,
                public_keys,
                proofs,
                scratch,
            )
        } else {
            iroha_crypto::ed25519_verify_batch_preparsed_deterministic_with_scratch(
                messages,
                signatures,
                public_keys,
                scratch,
            )
        };
        #[cfg(test)]
        let verified = if crate::tx::admission_work::batch_refused(public_keys) {
            Err(iroha_crypto::Error::BadSignature)
        } else {
            verified
        };
        match verified {
            Ok(()) => ChunkVerdict::Verified,
            Err(_) => iroha_crypto::ed25519_first_bad_preparsed_deterministic_with_scratch(
                messages,
                signatures,
                public_keys,
                scratch,
            )
            .map_or(ChunkVerdict::Unverified, |(first_bad, detail)| {
                ChunkVerdict::Failed(first_bad, detail)
            }),
        }
    };
    if let Some(pool) = pool.filter(|_| chunks > 1) {
        // Indexed collection preserves the sender's chunk boundaries and error order.
        return pool.install(|| {
            (0..chunks)
                .into_par_iter()
                .map_init(new_scratch, check)
                .collect()
        });
    }
    let mut scratch = new_scratch();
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
            let results = verify(
                &messages[..n],
                &sigs[..n],
                &keys[..n],
                cap,
                Some(&pool),
                None,
            );
            assert_eq!(results, vec![ChunkVerdict::Verified; n.div_ceil(cap.get())]);
        }
        let strict =
            |index: usize| keys[index].verify_equation_for_evidence(&values[index], sigs[index]);
        let results = verify(&messages, &sigs, &keys, cap, Some(&pool), Some(&strict));
        assert_eq!(results, vec![ChunkVerdict::Verified; 3]);
        norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(1024, 1024, 1024, 1024, 16),
            || {
                let never_issue = |_| panic!("metered caller exported signature evidence");
                assert_eq!(
                    verify(
                        &messages,
                        &sigs,
                        &keys,
                        cap,
                        Some(&pool),
                        Some(&never_issue)
                    ),
                    results
                );
            },
        );
        // Distinct failures in two complete chunks and the short tail.
        for index in [2, 3, 4, 10] {
            sigs[index] = sigs[0];
        }
        let sequential = verify(&messages, &sigs, &keys, cap, None, None);
        let parallel = verify(&messages, &sigs, &keys, cap, Some(&pool), None);
        assert_eq!(parallel, sequential);
        let mixed =
            |index: usize| keys[index].verify_equation_for_evidence(&values[index], sigs[index]);
        assert_eq!(
            verify(&messages, &sigs, &keys, cap, Some(&pool), Some(&mixed)),
            sequential
        );
        assert_eq!(
            parallel
                .into_iter()
                .map(|verdict| match verdict {
                    ChunkVerdict::Failed(first_bad, _) => first_bad,
                    other => panic!("a chunk with a bad signature failed: {other:?}"),
                })
                .collect::<Vec<_>>(),
            [2, 0, 2]
        );
    }

    /// A chunk whose batch is refused although every equation holds (a local refusal such as
    /// a scratch allocation) leaves every member unverified, whatever the cap, the worker pool
    /// or the available evidence; it never names a failing member (review round 3A, A1).
    #[test]
    fn a_refused_batch_of_valid_equations_gives_no_member_a_verdict() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let key = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let parsed =
            iroha_crypto::ed25519_parse_public_key(key.public_key().try_to_bytes().unwrap().1)
                .unwrap();
        let values = (0..5u8).map(|n| [n; 32]).collect::<Vec<_>>();
        let signed = values
            .iter()
            .map(|m| Signature::new(key.private_key(), m))
            .collect::<Vec<_>>();
        let messages = values.iter().map(<[_; 32]>::as_slice).collect::<Vec<_>>();
        let sigs = signed.iter().map(Signature::payload).collect::<Vec<_>>();
        let keys = vec![parsed; values.len()];
        let evidence =
            |index: usize| keys[index].verify_equation_for_evidence(&values[index], sigs[index]);
        let evidence: &(dyn Fn(usize) -> Option<Ed25519EquationEvidence> + Sync) = &evidence;
        let _refused = crate::tx::admission_work::RefuseBatches::for_key(&parsed);
        for cap in [1, 2, 5] {
            let cap = NonZeroUsize::new(cap).unwrap();
            let chunks = values.len().div_ceil(cap.get());
            for (pool, issue) in [
                (None, None),
                (Some(&pool), None),
                (Some(&pool), Some(evidence)),
            ] {
                assert_eq!(
                    verify(&messages, &sigs, &keys, cap, pool, issue),
                    vec![ChunkVerdict::Unverified; chunks],
                    "cap {cap}"
                );
            }
        }
    }
}
