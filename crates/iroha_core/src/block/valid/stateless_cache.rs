//! Retain verified block envelopes in the node's bounded stateless cache.

use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    num::NonZeroUsize,
};

use super::{PreparedBlockTransaction, State, StatelessValidationContext, VerifiedSignature};
use crate::tx::BlockInputsChecked;

/// Prove that the last `cap` rows install `cap` distinct full envelope keys.
/// Unequal fingerprints imply unequal keys. Equal fingerprints, even from
/// different keys, simply decline the optimization. No fingerprint can grant
/// a receipt, identify a transaction or select an eviction victim.
///
/// The signed-height buffer has no remaining readers after static validation.
/// Sorting its prefix in place needs no new allocation and leaves all original
/// inputs, the gate, and the replay index untouched.
pub(super) fn covering_suffix<'a, 'b>(
    prepared: &'a [PreparedBlockTransaction<'b>],
    checked: &BlockInputsChecked<'b>,
    cap: usize,
    scratch: &mut [Option<NonZeroUsize>],
) -> Option<&'a [PreparedBlockTransaction<'b>]> {
    if cap == 0 || prepared.len() <= cap {
        return None;
    }
    let suffix = &prepared[prepared.len() - cap..];
    let fingerprints = scratch.get_mut(..cap)?;
    for (slot, row) in fingerprints.iter_mut().zip(suffix) {
        let identities = row.signed.as_ref()?.block_input_identities(checked)?;
        let mut hasher = DefaultHasher::new();
        identities.stateless_cache_key.hash(&mut hasher);
        // None represents zero. A narrower word can only increase collisions.
        #[allow(clippy::cast_possible_truncation)]
        let word = hasher.finish() as usize;
        *slot = NonZeroUsize::new(word);
    }
    fingerprints.sort_unstable();
    fingerprints
        .windows(2)
        .all(|pair| pair[0] != pair[1])
        .then_some(suffix)
}

/// Store the same receipts in the same oldest-to-newest order as the full
/// insertion walk. A hit removes its previous position and appends a new one.
/// Thus after `cap` distinct final writes no earlier position can survive,
/// including a previous occurrence of any retained key. Time bounds affect
/// lookup only. The private order counter can restart at zero as on a context
/// reset, since there is no surviving position to compare with the new ones.
pub(super) fn refresh<'b>(
    state: &State,
    cap: usize,
    context: StatelessValidationContext,
    max_clock_drift_ms: u128,
    prepared: &[PreparedBlockTransaction<'b>],
    checked: &BlockInputsChecked<'b>,
    scratch: &mut [Option<NonZeroUsize>],
) {
    let suffix = covering_suffix(prepared, checked, cap, scratch);
    let mut cache = state.stateless_validation_cache().lock();
    if suffix.is_some() {
        // Use the existing clear operation under the same single lock as the
        // insertions. Neither zero capacity nor partial contents escape.
        cache.set_cap(0);
    }
    cache.set_cap(cap);
    cache.ensure_context(context);
    for row in suffix.unwrap_or(prepared) {
        let Some((tx, identities)) = row.signed.as_ref().and_then(|signed| {
            signed
                .block_input_identities(checked)
                .map(|identities| (signed.tx(), identities))
        }) else {
            continue;
        };
        let expires_at_ms = tx
            .time_to_live()
            .and_then(|ttl| tx.creation_time().checked_add(ttl))
            .map(|expires_at| expires_at.as_millis());
        let not_before_ms = tx
            .creation_time()
            .as_millis()
            .saturating_sub(max_clock_drift_ms);
        cache.insert_verified(
            VerifiedSignature(identities.stateless_cache_key),
            expires_at_ms,
            not_before_ms,
        );
    }
}
