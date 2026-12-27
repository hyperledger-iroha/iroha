//! Read the physical transaction membership of an isolated Taira recovery.

use iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1;

use super::{
    State, is_stable_state_view_generation,
    storage_transactions::{TransactionsStorage, authority::TransactionMembershipSide},
};

// Match the isolated adoption importer's retained_history::MAX_ENTRIES. Keep
// its predecessor codecs and their dependencies out of the node.
const MAX_ENTRIES: usize = 262_144;

impl State {
    /// Export the current external replay index through the commissioned Taira
    /// archive height, ordered by entrypoint. This includes rejected entries.
    ///
    /// For offline readback on a temporary replay copy only. The caller must
    /// require a fully matched replay and compare the independent receipt scan
    /// before publishing anything. This observation grants no authority.
    ///
    /// # Errors
    /// Refuses a missing or inconsistent history, an unstable or unavailable
    /// committed cut, and incomplete, duplicate or oversized membership.
    pub fn taira_replay_membership(&self) -> Result<Vec<([u8; 32], u64)>, String> {
        let before = self.state_view_generation();
        let kura = self.kura();
        if !kura.is_temporary_staging() {
            return Err("Taira membership requires the temporary replay store".into());
        }
        let pins = kura
            .taira_encoding_boundary()
            .ok_or("missing Taira encoding pins")?;
        if self.chain_id_ref().as_ref() != TAIRA_CHAIN_ID_V1
            || self.network_id_ref() != &pins.network
        {
            return Err("Taira membership belongs to a different network".into());
        }
        let journal = kura.exact_replay_boundary().map_err(|e| e.to_string())?;
        pins.check_prefix(&journal.hashes)
            .map_err(|e| e.to_string())?;
        let height = journal.count;
        if height
            .checked_sub(pins.last_archived)
            .is_none_or(|suffix| suffix < 2)
            || !self.committed_block_hashes_match(&journal.hashes)
        {
            return Err("Taira State differs from the original replay journal".into());
        }
        drop(journal);
        let rows = committed_prefix(&self.transactions, height, pins.last_archived, MAX_ENTRIES)?;
        if !is_stable_state_view_generation(before, self.state_view_generation()) {
            return Err("Taira State changed during membership readback".into());
        }
        Ok(rows)
    }
}

fn committed_prefix(
    storage: &TransactionsStorage,
    height: u64,
    through: u64,
    limit: usize,
) -> Result<Vec<([u8; 32], u64)>, String> {
    let owner = storage
        .try_membership_observation()
        .map_err(|e| e.to_string())?;
    // Both current and rollback visit the history. Allow one additional
    // inventory's worth of post-cut work, without relaxing the export limit.
    let visits = limit
        .checked_mul(4)
        .ok_or("Taira membership visit limit overflow")?;
    let cut = owner
        .membership_authority_cut(visits)
        .map_err(|e| e.to_string())?;
    if through == 0 || through > height || cut.frontier_height() != height {
        return Err("Taira membership frontier differs from State".into());
    }
    let mut rows = Vec::new();
    rows.try_reserve_exact(cut.row_visits().min(limit))
        .map_err(|e| e.to_string())?;
    let mut genesis = false;
    cut.visit(|side, key, at| {
        if side == TransactionMembershipSide::Current && at <= through {
            if rows.len() == limit {
                return Err("Taira membership exceeds the retained history limit");
            }
            genesis |= at == 1;
            rows.push((*key.as_ref(), at));
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    drop(owner);
    rows.sort_unstable();
    if !genesis || rows.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("Taira membership lacks genesis or repeats an entrypoint".into());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use iroha_crypto::{Hash, HashOf};

    use super::*;

    #[test]
    fn committed_membership_includes_hot_tip_and_excludes_rollback_and_later_rows() {
        let storage = TransactionsStorage::new();
        let key = |n: u8| HashOf::from_untyped_unchecked(Hash::new([n]));
        let mut expected = vec![(*key(1).as_ref(), 1), (*key(2).as_ref(), 2)];
        expected.sort_unstable();
        for n in 1..=2 {
            storage.record_committed_entrypoint_membership_for_tests(
                [key(n)],
                NonZeroUsize::new(usize::from(n)).unwrap(),
            );
        }
        assert_eq!(committed_prefix(&storage, 2, 2, 2).unwrap(), expected);
        assert!(committed_prefix(&storage, 2, 2, 1).is_err());
        assert!(committed_prefix(&storage, 3, 2, 2).is_err());
        // A reappearing key at the new tip shadows its rollback row. It
        // must surface as missing at comparison, never as an old receipt.
        storage.record_committed_entrypoint_membership_for_tests(
            [key(2), key(3)],
            NonZeroUsize::new(3).unwrap(),
        );
        assert_eq!(
            committed_prefix(&storage, 3, 2, 2).unwrap(),
            vec![(*key(1).as_ref(), 1)]
        );
        let busy = storage.try_membership_observation().unwrap();
        assert!(committed_prefix(&storage, 3, 2, 2).is_err());
        drop(busy);
        assert!(committed_prefix(&storage, 3, 2, 2).is_ok());
        let missing_genesis = TransactionsStorage::new();
        missing_genesis.record_committed_entrypoint_membership_for_tests(
            [key(2)],
            NonZeroUsize::new(2).unwrap(),
        );
        assert!(committed_prefix(&missing_genesis, 2, 2, 2).is_err());
    }
}
