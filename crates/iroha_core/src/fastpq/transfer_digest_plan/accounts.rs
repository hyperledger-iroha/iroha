//! Block-owned, immutable account projections for repeated transfer sources.
//!
//! These are preimages and digest values only. Every execution reads the
//! original controller, multisig state, balances and policy from its own child.

use super::*;
use crate::fastpq::{PoseidonWordPacker, append_encoded_words};
use crate::kagemusha_wallet_v1::custody::ReserveProjection;
use crate::smartcontracts::isi::{
    asset::isi::{DirectTransferFrame, OrdinaryBurnFrame},
    multisig::multisig_account_state_key,
};
use iroha_data_model::{account::AccountId, asset::AssetDefinitionId};
use iroha_primitives::numeric::Quantity;
use std::sync::OnceLock;

const MAX_ACCOUNTS: usize = 256;
const ACCOUNT_HINTS: usize = 4 * MAX_ACCOUNTS;
const _: () = assert!(MAX_ACCOUNTS <= u8::MAX as usize + 1 && ACCOUNT_HINTS.is_power_of_two());
const PATH_CAPACITY: usize = 128;
// Regardless of alignment, a 32-byte call and the delimiter close five words.
const CALL_WORDS: usize = 5;

/// State of the canonical packer immediately before the call. The owning row
/// binds the source account. Keep only fixed-size fields in the charged row.
pub(super) struct TransferPrefix {
    destination: AccountId,
    definition: AssetDefinitionId,
    mantissa: u64,
    scale: u32,
    words: [u64; MAX_WORDS - CALL_WORDS],
    len: usize,
    pending_bytes: [u8; 8],
    pending_len: usize,
}

fn compact_layout() -> bool {
    norito::core::effective_decode_flags().unwrap_or_else(norito::core::default_encode_flags)
        == norito::core::WireLayout::Compact.code()
}

impl TransferPrefix {
    fn matches(&self, to: &AccountId, asset: &AssetDefinitionId, amount: &Quantity) -> bool {
        &self.destination == to
            && &self.definition == asset
            && self.scale == amount.scale()
            && amount.mantissa().try_to_u64() == Some(self.mantissa)
    }

    /// Use the same four encodings, in order, as `append_transfer_fields`.
    /// Leave the caller's staging vector empty even on a width miss.
    fn capture(transfer: &TransferAsset, scratch: &mut Vec<u64>) -> Option<Self> {
        scratch.clear();
        let mantissa = transfer.object.mantissa().try_to_u64()?;
        let mut packer = PoseidonWordPacker::new(scratch);
        append_encoded_words(&mut packer, transfer.source.account());
        append_encoded_words(&mut packer, &transfer.destination);
        append_encoded_words(&mut packer, transfer.source.definition());
        append_encoded_words(&mut packer, &transfer.object);
        let mut words = [0; MAX_WORDS - CALL_WORDS];
        let len = packer.words.len();
        let Some(dst) = words.get_mut(..len) else {
            packer.words.clear();
            return None;
        };
        dst.copy_from_slice(packer.words);
        packer.words.clear();
        Some(Self {
            destination: transfer.destination.clone(),
            definition: transfer.source.definition().clone(),
            mantissa,
            scale: transfer.object.scale(),
            words,
            len,
            pending_bytes: packer.pending_bytes,
            pending_len: packer.pending_len,
        })
    }

    /// Resume with the live call, including any word shared with the quantity.
    pub(super) fn pack(&self, words: &mut Vec<u64>, call: &Hash) {
        words.clear();
        words.reserve(self.len + CALL_WORDS);
        words.extend_from_slice(&self.words[..self.len]);
        let mut packer = PoseidonWordPacker {
            words,
            pending_bytes: self.pending_bytes,
            pending_len: self.pending_len,
        };
        packer.update(call.as_ref());
        packer.finish();
    }
}

struct AccountRow {
    id: AccountId,
    digest: Hash,
    path: [u8; PATH_CAPACITY],
    len: usize,
    prefix: Option<TransferPrefix>,
    frame: OnceLock<DirectTransferFrame>,
    burn: OnceLock<OrdinaryBurnFrame>,
    // Keep the principal and fee projections inline in the charged row.
    reserve: [OnceLock<ReserveProjection>; 2],
}

#[derive(Default)]
pub(super) struct Accounts {
    rows: Option<ChargedBuffer<AccountRow>>,
    hints: Option<ChargedBuffer<u8>>,
    /// Hide all projections until the owning Network plan accepts these rows.
    pub(super) staged: bool,
}

impl Accounts {
    pub(super) fn new(count: usize, budget: &AllocationBudget) -> Self {
        if count < 8 || !norito::core::unmetered_encode_root() {
            return Self::default();
        }
        Self {
            rows: ChargedBuffer::new(count.min(MAX_ACCOUNTS), budget).ok(),
            hints: None,
            staged: false,
        }
    }

    fn observe(&mut self, id: &AccountId) -> Option<&mut AccountRow> {
        let rows = self.rows.as_mut()?;
        let index = match rows.as_slice().binary_search_by(|row| row.id.cmp(id)) {
            Ok(index) => return rows.as_mut_slice().get_mut(index),
            Err(index) if rows.as_slice().len() < rows.capacity() => index,
            Err(_) => return None,
        };
        let key = multisig_account_state_key(id);
        let bytes = key.as_ref().as_bytes();
        let mut path = [0; PATH_CAPACITY];
        let dst = path.get_mut(..bytes.len())?;
        dst.copy_from_slice(bytes);
        self.hints = None;
        rows.insert_reserved(
            index,
            AccountRow {
                id: id.clone(),
                digest: crate::fastpq::authority_digest(id),
                path,
                len: bytes.len(),
                prefix: None,
                frame: OnceLock::new(),
                burn: OnceLock::new(),
                reserve: Default::default(),
            },
        );
        rows.as_mut_slice().get_mut(index)
    }

    /// Only the original signed input pass can install a prefix.
    pub(super) fn payment_prefix(
        &mut self,
        transfer: &TransferAsset,
        scratch: &mut Vec<u64>,
    ) -> Option<&TransferPrefix> {
        if !norito::core::unmetered_encode_root() {
            return None;
        }
        let row = self.observe(transfer.source.account())?;
        if !compact_layout() {
            return None;
        }
        if row.prefix.is_none() {
            row.prefix = TransferPrefix::capture(transfer, scratch);
            return row.prefix.as_ref();
        }
        row.prefix.as_ref().filter(|p| {
            p.matches(
                &transfer.destination,
                transfer.source.definition(),
                &transfer.object,
            )
        })
    }

    /// Live movement and inventory callers still compare the entire packed row.
    pub(super) fn delta_prefix(&self, delta: &TransferDeltaTranscript) -> Option<&TransferPrefix> {
        let prefix = self.find(&delta.from_account)?.prefix.as_ref()?;
        (compact_layout()
            && prefix.matches(&delta.to_account, &delta.asset_definition, &delta.amount))
        .then_some(prefix)
    }

    // Skip the class and curve bytes. A shared slot is harmless because the
    // actual selection below compares the complete account identity.
    fn slot(id: &AccountId) -> usize {
        let bytes = id.id_bytes().as_bytes();
        usize::from(u16::from_le_bytes([bytes[2], bytes[3]])) & (ACCOUNT_HINTS - 1)
    }

    /// Build only after all sorted insertions and both payment run admissions.
    /// A single byte points at one of at most 256 rows. Unfilled slots suggest
    /// row zero. Collisions and misses still use the original ordered search.
    /// Report missing backing so staging can give up all speculative charges.
    pub(super) fn index(&mut self, budget: &AllocationBudget) -> bool {
        let Some(rows) = self.rows.as_ref().map(|rows| rows.as_slice()) else {
            return false;
        };
        if rows.len() < 8 {
            return true;
        }
        let Ok(mut hints) = ChargedBuffer::new(ACCOUNT_HINTS, budget) else {
            return false;
        };
        for _ in 0..ACCOUNT_HINTS {
            hints.push_reserved(0);
        }
        for (index, row) in rows.iter().enumerate() {
            hints.as_mut_slice()[Self::slot(&row.id)] =
                u8::try_from(index).expect("bounded account projection");
        }
        self.hints = Some(hints);
        true
    }

    fn find(&self, id: &AccountId) -> Option<&AccountRow> {
        if self.staged || !norito::core::unmetered_encode_root() {
            return None;
        }
        let rows = self.rows.as_ref()?.as_slice();
        if let Some(hints) = &self.hints {
            let row = &rows[usize::from(hints.as_slice()[Self::slot(id)])];
            if &row.id == id {
                return Some(row);
            }
        }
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
    use iroha_data_model::account::commitment::AccountIdBytes;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    #[test]
    fn account_hints_keep_colliding_identities_exact_and_respect_scratch_limits() {
        let account = |slot: u8, tag: u8| {
            let mut bytes = ALICE_ID.id_bytes().to_array();
            bytes[2] = slot;
            bytes[49] = tag;
            AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap())
        };
        let rows = MAX_ACCOUNTS * size_of::<AccountRow>();
        for extra in [0, ACCOUNT_HINTS] {
            let budget = AllocationBudget::new(rows + extra);
            let mut accounts = Accounts::new(MAX_ACCOUNTS, &budget);
            for slot in (0..=u8::MAX).rev() {
                accounts.observe(&account(slot, 0)).unwrap();
            }
            assert_eq!(accounts.index(&budget), extra == ACCOUNT_HINTS);
            assert_eq!(budget.reserved_bytes(), rows + extra);
            if let Some(hints) = &accounts.hints {
                assert_eq!(
                    hints.as_slice()[Accounts::slot(&account(u8::MAX, 0))],
                    u8::MAX
                );
            }
            for slot in 0..=u8::MAX {
                let id = account(slot, 0);
                assert_eq!(
                    accounts.find(&id).unwrap().digest,
                    crate::fastpq::authority_digest(&id)
                );
                assert!(accounts.find(&account(slot, 1)).is_none());
            }
            {
                let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
                assert!(accounts.find(&account(0, 0)).is_none());
            }
            drop(accounts);
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    #[test]
    fn colliding_registered_accounts_fall_back_to_the_ordered_projection() {
        let budget = AllocationBudget::new(1 << 20);
        let mut accounts = Accounts::new(8, &budget);
        let ids = (0..8).map(|tag| {
            let mut bytes = ALICE_ID.id_bytes().to_array();
            bytes[49] = tag;
            AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap())
        });
        for id in ids.clone() {
            accounts.observe(&id).unwrap();
        }
        accounts.index(&budget);
        assert!(accounts.hints.is_some());
        for id in ids {
            assert_eq!(accounts.find(&id).unwrap().id, id);
        }
    }

    #[test]
    fn only_original_accounts_reuse_projections_without_mutable_state() {
        let budget = AllocationBudget::new(1 << 20);
        let mut plan = PreparedTransferDigests(None, Accounts::new(1000, &budget), None);
        assert_eq!(
            budget.reserved_bytes(),
            MAX_ACCOUNTS * size_of::<AccountRow>()
        );
        let full_plan_bytes = 20_000 * (size_of::<PaymentDigest>() + 4 * size_of::<u16>())
            + budget.reserved_bytes()
            + ACCOUNT_HINTS;
        assert!(2 * full_plan_bytes <= PREPARATION_BUDGET.limit_bytes());
        for _ in 0..400 {
            plan.1.observe(&ALICE_ID).unwrap();
        }
        assert_eq!(plan.1.rows.as_ref().unwrap().as_slice().len(), 1);
        assert!(plan.multisig_path(&BOB_ID).is_none());
        assert!(plan.direct_frame(&BOB_ID).is_none());
        assert!(plan.burn_frame(&BOB_ID).is_none());
        assert!(plan.reserve_projection(&BOB_ID).is_none());
        assert_eq!(
            plan.authority_digest(&BOB_ID),
            crate::fastpq::authority_digest(&BOB_ID)
        );
        plan.1.observe(&BOB_ID).unwrap();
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
        assert!(Accounts::new(100, &AllocationBudget::new(1)).rows.is_none());
    }
}
