//! Block-owned, immutable account projections for repeated transfer sources.
//!
//! These are preimages and digest values only. Every execution reads the
//! original controller, multisig state, balances and policy from its own child.

use super::*;
use crate::kagemusha_wallet_v1::custody::ReserveProjection;
use crate::smartcontracts::isi::{
    asset::isi::{DirectTransferFrame, OrdinaryBurnFrame},
    multisig::multisig_account_state_key,
};
use iroha_data_model::account::AccountId;
use std::sync::OnceLock;

const MAX_ACCOUNTS: usize = 256;
const PATH_CAPACITY: usize = 128;

struct AccountRow {
    id: AccountId,
    digest: Hash,
    path: [u8; PATH_CAPACITY],
    len: usize,
    frame: OnceLock<DirectTransferFrame>,
    burn: OnceLock<OrdinaryBurnFrame>,
    // Keep the principal and fee projections inline in the charged row.
    reserve: [OnceLock<ReserveProjection>; 2],
}

#[derive(Default)]
pub(super) struct Accounts(Option<ChargedBuffer<AccountRow>>);

impl Accounts {
    pub(super) fn new(count: usize, budget: &AllocationBudget) -> Self {
        if count < 8 || !norito::core::unmetered_encode_root() {
            return Self::default();
        }
        Self(ChargedBuffer::new(count.min(MAX_ACCOUNTS), budget).ok())
    }

    pub(super) fn observe(&mut self, id: &AccountId) {
        let Some(rows) = self.0.as_mut() else { return };
        if rows.as_slice().len() == rows.capacity() {
            return;
        }
        let Err(index) = rows.as_slice().binary_search_by(|row| row.id.cmp(id)) else {
            return;
        };
        let key = multisig_account_state_key(id);
        let bytes = key.as_ref().as_bytes();
        let mut path = [0; PATH_CAPACITY];
        let Some(dst) = path.get_mut(..bytes.len()) else {
            return;
        };
        dst.copy_from_slice(bytes);
        rows.insert_reserved(
            index,
            AccountRow {
                id: id.clone(),
                digest: crate::fastpq::authority_digest(id),
                path,
                len: bytes.len(),
                frame: OnceLock::new(),
                burn: OnceLock::new(),
                reserve: Default::default(),
            },
        );
    }

    fn find(&self, id: &AccountId) -> Option<&AccountRow> {
        if !norito::core::unmetered_encode_root() {
            return None;
        }
        let rows = self.0.as_ref()?.as_slice();
        let pos = rows.binary_search_by(|row| row.id.cmp(id)).ok()?;
        Some(&rows[pos])
    }
}

impl PreparedTransferDigests {
    /// Use only a key derived from this exact account. The lookup itself
    /// always runs on the current transaction's smart-contract state.
    pub(crate) fn multisig_path(&self, id: &AccountId) -> Option<&str> {
        let row = self.1.find(id)?;
        std::str::from_utf8(&row.path[..row.len]).ok()
    }

    /// The authority digest has no amount, call hash or mutable State input.
    pub(crate) fn authority_digest(&self, id: &AccountId) -> Hash {
        self.1
            .find(id)
            .map_or_else(|| crate::fastpq::authority_digest(id), |row| row.digest)
    }

    /// Two exact asset projections per admitted payer. Only the custody module
    /// can initialize them. A hit never replaces a ledger lookup.
    pub(crate) fn reserve_projection(
        &self,
        id: &AccountId,
    ) -> Option<&[OnceLock<ReserveProjection>; 2]> {
        self.1.find(id).map(|row| &row.reserve)
    }

    /// The native burn handler owns the sole typed supply preimage.
    pub(crate) fn burn_frame(&self, id: &AccountId) -> Option<&OnceLock<OrdinaryBurnFrame>> {
        self.1.find(id).map(|row| &row.burn)
    }

    /// One typed binding per payer. Only the originating movement module
    /// constructs the frame and checks its complete resolved identity.
    pub(crate) fn direct_frame(&self, id: &AccountId) -> Option<&OnceLock<DirectTransferFrame>> {
        self.1.find(id).map(|row| &row.frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    #[test]
    fn only_original_accounts_reuse_projections_without_mutable_state() {
        let budget = AllocationBudget::new(1 << 20);
        let mut plan = PreparedTransferDigests(None, Accounts::new(1000, &budget));
        assert_eq!(
            budget.reserved_bytes(),
            MAX_ACCOUNTS * size_of::<AccountRow>()
        );
        let full_plan_bytes = 20_000 * size_of::<PaymentDigest>() + budget.reserved_bytes();
        assert!(2 * full_plan_bytes <= PREPARATION_BUDGET.limit_bytes());
        for _ in 0..400 {
            plan.1.observe(&ALICE_ID);
        }
        assert_eq!(plan.1.0.as_ref().unwrap().as_slice().len(), 1);
        assert!(plan.multisig_path(&BOB_ID).is_none());
        assert!(plan.direct_frame(&BOB_ID).is_none());
        assert!(plan.burn_frame(&BOB_ID).is_none());
        assert!(plan.reserve_projection(&BOB_ID).is_none());
        assert_eq!(
            plan.authority_digest(&BOB_ID),
            crate::fastpq::authority_digest(&BOB_ID)
        );
        plan.1.observe(&BOB_ID);
        for id in [&*ALICE_ID, &*BOB_ID] {
            assert_eq!(
                plan.multisig_path(id),
                Some(multisig_account_state_key(id).as_ref())
            );
            assert_eq!(
                plan.authority_digest(id),
                crate::fastpq::authority_digest(id)
            );
            assert!(plan.direct_frame(id).is_some());
            assert!(plan.burn_frame(id).is_some());
            assert!(
                plan.reserve_projection(id)
                    .unwrap()
                    .iter()
                    .all(|slot| slot.get().is_none())
            );
            let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
            assert!(plan.multisig_path(id).is_none());
            assert!(plan.direct_frame(id).is_none());
            assert!(plan.burn_frame(id).is_none());
            assert!(plan.reserve_projection(id).is_none());
        }
        drop(plan);
        assert_eq!(budget.reserved_bytes(), 0);
        assert!(Accounts::new(100, &AllocationBudget::new(1)).0.is_none());
    }
}
