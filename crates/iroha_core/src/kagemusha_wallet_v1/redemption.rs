//! Redemption index for the independently selected ordinary ledger implementation.
//!
//! The original issuance and replay rows stay immutable. A successful payout adds
//! an attribution next to the replay marker. The positive count is root-local.
//! No reserve balance, withdrawal request or disconnected wallet is a liability oracle.

use super::{storage::*, *};
use crate::state::{StorageReadOnly as _, WorldReadOnly};
use iroha_data_model::{
    isi::kagemusha_wallet::KagemushaWalletLedgerV1, runtime::definition::RootSelectionV1,
};
use std::collections::BTreeMap;

pub(super) const OUTSTANDING: u8 = 19;
pub(super) const PAID_UNLOAD: u8 = 20;
pub(super) const PAID_FEE: u8 = 21;
pub(super) const POSITIVE: u8 = 22;
const MAX_ROW: usize = 2048;
type Key = KagemushaWalletLedgerKeyV1;
type Row = (Key, Vec<u8>);

/// A scope digest binds the registered asset, account and balance partition.
#[derive(Clone, Copy, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::PayoutAttribution")]
struct Attribution {
    asset: Digest,
    reserve: Digest,
    replay: Digest,
}

fn replay_digest(
    scheme: &Digest,
    asset: &Digest,
    reserve: &Digest,
    payout: &KagemushaWalletPayoutRecordV1,
) -> Result<Digest> {
    Ok(*iroha_crypto::Hash::new_from_chunks(&[
        b"iroha:kagemusha:redemption-attribution:v1\0",
        scheme,
        asset,
        reserve,
        &encode(payout)?,
    ])
    .as_ref())
}

fn count_key() -> Key {
    let namespace = *iroha_crypto::Hash::new(b"iroha:kagemusha:redemption-count:v1\0").as_ref();
    key(POSITIVE, namespace, namespace)
}

fn payout_link(replay: &Key) -> Result<Key> {
    let (tag, scheme, id, _) = replay.components();
    Ok(key(
        match tag {
            UNLOAD => PAID_UNLOAD,
            FEE => PAID_FEE,
            _ => return Err(Error::Binding),
        },
        scheme,
        id,
    ))
}

fn selected(selection: &RootSelectionV1) -> Result<bool> {
    let Some(binding) = selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
    else {
        return Ok(false);
    };
    let catalog = crate::runtime::release_catalog().map_err(|_| Error::Unavailable)?;
    Ok(catalog.native_module(&binding.implementation)
        == Some(crate::runtime::catalog::additions::KAGEMUSHA_REDEMPTION.module))
}

// A single ordered seek. Lack of attribution on an existing root never means zero.
fn contains(world: &impl WorldReadOnly, tag: u8) -> bool {
    let first = key(tag, [0; 32], [0; 32]);
    let end = key(tag + 1, [0; 32], [0; 32]);
    world
        .kagemusha_wallet_ledger()
        .range(first..end)
        .next()
        .is_some()
}

/// One completion graph per root. An unindexed history retains the graph until
/// an authenticated migration can establish a complete accounting cut.
pub(crate) fn live(world: &impl WorldReadOnly) -> bool {
    if !contains(world, ISSUANCE) {
        return false;
    }
    let rows = world.kagemusha_wallet_ledger();
    !contains(world, OUTSTANDING)
        || !matches!(
            rows.get(&count_key()).map(|v| decode::<u64>(v, MAX_ROW)),
            Some(Ok(0))
        )
}

/// The first indexed producer cannot adopt unattributed discharges. After a drain
/// the implementation can be disabled or retired, never mixed with unindexed writes.
pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    next: &RootSelectionV1,
    height: u64,
) -> Result<()> {
    let current = world.runtime_selection();
    let wire = KagemushaWalletLedgerV1::WIRE_ID;
    let binding = next.bindings.iter().find(|b| b.wire_id == wire);
    if selected(next)? {
        if !selected(current)? {
            // The new implementation is compiled against the original interface.
            // Existing discharges cannot be apportioned by inspecting balances.
            let catalog = crate::runtime::release_catalog().map_err(|_| Error::Unavailable)?;
            let original = catalog
                .baseline
                .bindings
                .iter()
                .find(|b| b.wire_id == wire)
                .ok_or(Error::Binding)?;
            let new = binding.ok_or(Error::Binding)?;
            if new.interface != original.interface
                || !current.bindings.contains(original)
                || [ISSUANCE, UNLOAD, FEE]
                    .into_iter()
                    .any(|kind| contains(world, kind))
            {
                return Err(Error::Unavailable);
            }
            if let Some(kind) = crate::runtime::restricted_dataspace_read::inherited_restriction(
                current,
                height,
                wire,
                crate::runtime::catalog::additions::KAGEMUSHA_REDEMPTION.module,
            )
            .map_err(|_| Error::Binding)?
                && !next
                    .restrictions
                    .iter()
                    .any(|r| r.definition == new.implementation && r.restriction == kind.at(height))
            {
                return Err(Error::Binding);
            }
        }
    } else if contains(world, OUTSTANDING) && binding.is_some() {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// Restore one complete World cut. This scan is never used for activation.
/// Ledger validation authenticates each original verifier row against its scheme,
/// signed manifest and authorizing registration before the keyed presence check.
/// A single scheme-wide installation may serve several registered assets.
pub(crate) fn validate_generation(world: &impl WorldReadOnly) -> Result<()> {
    use iroha_primitives::numeric::{Numeric, Quantity};

    let rows = world.kagemusha_wallet_ledger();
    super::validate_snapshot(rows.iter(), |k| rows.get(k).map(Vec::as_slice))?;
    validate_producer(world)?;
    let start = key(OUTSTANDING, [0; 32], [0; 32]);
    let end = key(OUTSTANDING + 1, [0; 32], [0; 32]);
    for (bucket, bytes) in rows.range(start..end) {
        let remaining: u128 = decode(bytes, MAX_ROW)?;
        if remaining == 0 {
            continue;
        }
        let (_, scheme, asset, _) = bucket.components();
        let encoded = rows
            .get(&key(REGISTRATION, scheme, asset))
            .ok_or(Error::Unavailable)?;
        let registration: Registration = decode(encoded, encoded.len())?;
        wsv::require_registered_asset(world, &registration)?;
        let reserve = custody::reserve_id(&registration);
        let due = Quantity::try_from_numeric(
            Numeric::try_new(remaining, registration.asset.scale).map_err(|_| Error::Overflow)?,
        )
        .map_err(|_| Error::Overflow)?;
        if world
            .assets()
            .get(&reserve)
            .is_none_or(|balance| balance.as_ref() < &due)
        {
            return Err(Error::InsufficientFunds);
        }
        if rows.get(&artifacts::key(scheme)).is_none() {
            return Err(Error::ArtifactsUnavailable);
        }
    }
    Ok(())
}

// Existence of the selected producer does not imply that its completion
// path executes. Use the same selection and published definitions at issuance
// and restore. CompletionOnly preserves redemption for outstanding claims.
fn require_completion(world: &impl WorldReadOnly) -> Result<()> {
    if crate::runtime::obligations::can_admit_with_completion(
        world.runtime_selection(),
        &crate::runtime::change_set::PublishedDefinitions(world.runtime_definitions()),
        KagemushaWalletLedgerV1::WIRE_ID,
    ) {
        Ok(())
    } else {
        Err(Error::Lifecycle)
    }
}

/// Check the producer of the monetary records independently of backing.
pub(super) fn validate_producer(world: &impl WorldReadOnly) -> Result<()> {
    let indexed = contains(world, OUTSTANDING);
    if selected(world.runtime_selection())? {
        if [ISSUANCE, UNLOAD, FEE]
            .into_iter()
            .any(|kind| contains(world, kind))
            && (!indexed || world.kagemusha_wallet_ledger().get(&count_key()).is_none())
        {
            return Err(Error::Unavailable);
        }
        if live(world) {
            require_completion(world)?;
        }
    } else if indexed {
        if live(world)
            || world
                .runtime_selection()
                .bindings
                .iter()
                .any(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
        {
            return Err(Error::Conflict);
        }
    } else if live(world)
        && !crate::runtime::obligations::executable(
            world.runtime_selection(),
            KagemushaWalletLedgerV1::WIRE_ID,
        )
    {
        // Unattributed issuance pins the ledger even without a balance index.
        // Other interfaces in the original bundle may already have been
        // disabled at issuance, so its later admission check cannot apply here.
        return Err(Error::Lifecycle);
    }
    Ok(())
}

pub(super) fn validate_index_row(k: &Key, bytes: &[u8]) -> Result<()> {
    match k.components().0 {
        OUTSTANDING => {
            let _: u128 = decode(bytes, MAX_ROW)?;
        }
        POSITIVE if *k == count_key() => {
            let _: u64 = decode(bytes, MAX_ROW)?;
        }
        PAID_UNLOAD | PAID_FEE => {
            let link: Attribution = decode(bytes, MAX_ROW)?;
            if link.asset == [0; 32] || link.reserve == [0; 32] {
                return Err(Error::Binding);
            }
        }
        _ => return Err(Error::Binding),
    }
    Ok(())
}

fn change(before: u128, positive: u64, incoming: bool, gross: u128) -> Result<(u128, u64)> {
    if gross == 0 || (before != 0 && positive == 0) {
        return Err(Error::Binding);
    }
    let after = if incoming {
        before.checked_add(gross).ok_or(Error::Overflow)?
    } else {
        before.checked_sub(gross).ok_or(Error::InsufficientFunds)?
    };
    let count = match (before, after) {
        (0, 1..) => positive.checked_add(1).ok_or(Error::Overflow)?,
        (1.., 0) => positive.checked_sub(1).ok_or(Error::Binding)?,
        _ => positive,
    };
    Ok((after, count))
}

/// Compute every row before invoking the numeric owner. The caller appends
/// these only after the replay key wins and commits the entire batch atomically.
pub(super) fn stage(
    world: &impl WorldReadOnly,
    registration: &Registration,
    batch: &Batch,
) -> Result<Vec<Row>> {
    if !selected(world.runtime_selection())? {
        return Ok(Vec::new());
    }
    let rows = world.kagemusha_wallet_ledger();
    let mut additions = Vec::with_capacity(3);
    let (incoming, gross) = match (&batch.issuance, &batch.payout) {
        (Some(issuance), None) => {
            require_completion(world)?;
            let first = batch.transfers.first().ok_or(Error::Binding)?;
            if first.to != registration.reserve
                || first.amount != issuance.body.amount
                || match &batch.transfers[1..] {
                    [] => issuance.body.online_charge != 0,
                    [charge] => {
                        charge.amount != issuance.body.online_charge || charge.from != first.from
                    }
                    _ => true,
                }
            {
                return Err(Error::Binding);
            }
            (true, issuance.body.amount)
        }
        (None, Some(payout)) => {
            let debit = batch.transfers.iter().try_fold(0u128, |n, transfer| {
                if transfer.from != registration.reserve || transfer.to == registration.reserve {
                    return Err(Error::Binding);
                }
                n.checked_add(transfer.amount).ok_or(Error::Overflow)
            })?;
            if debit != payout.amount {
                return Err(Error::Binding);
            }
            let link = payout_link(&payout.key.ledger_key(batch.scheme))?;
            if rows.get(&link).is_some() {
                return Err(Error::Conflict);
            }
            let reserve = reserve_key(&custody::reserve_id(registration))?
                .components()
                .2;
            additions.push((
                link,
                encode(&Attribution {
                    asset: batch.asset,
                    reserve,
                    replay: replay_digest(&batch.scheme, &batch.asset, &reserve, payout)?,
                })?,
            ));
            (false, debit)
        }
        (None, None) if batch.transfers.is_empty() => return Ok(Vec::new()),
        _ => return Err(Error::Binding),
    };
    let bucket = key(OUTSTANDING, batch.scheme, batch.asset);
    let amount = rows
        .get(&bucket)
        .map(|b| decode::<u128>(b, MAX_ROW))
        .transpose()?
        .unwrap_or(0);
    let total = count_key();
    let positive = match rows.get(&total) {
        Some(bytes) => decode::<u64>(bytes, MAX_ROW)?,
        None if !contains(world, ISSUANCE) => 0,
        None => return Err(Error::Unavailable),
    };
    let (after, count) = change(amount, positive, incoming, gross)?;
    additions.push((bucket, encode(&after)?));
    additions.push((total, encode(&count)?));
    Ok(additions)
}

// Lifetime turnover need not fit a single balance. At most usize::MAX rows
// contribute u128 amounts and the stored balance is itself one of those rows.
#[derive(Default, PartialEq, Eq)]
struct Sum(u64, u128);
impl Sum {
    fn add(&mut self, amount: u128) -> Result<()> {
        let (lo, carry) = self.1.overflowing_add(amount);
        self.0 = self
            .0
            .checked_add(u64::from(carry))
            .ok_or(Error::Overflow)?;
        self.1 = lo;
        Ok(())
    }
}

#[derive(Default)]
struct Balance {
    expected_loads: u128,
    issued_loads: u128,
    funded: Sum,
    discharged: Sum,
    remaining: Option<u128>,
}

/// Scratch space is proportional to the number of immutable registrations.
/// No proof, credential, payout or historical issuance bytes are retained.
#[derive(Default)]
pub(super) struct Reconstruction {
    balances: BTreeMap<(Digest, Digest), Balance>,
    count: Option<u64>,
    event_paths: u128,
    rows: usize,
    payouts: usize,
    attributed: usize,
}
impl Reconstruction {
    pub(super) fn record<'a>(
        &mut self,
        k: &Key,
        bytes: &[u8],
        lookup: &impl Fn(&Key) -> Option<&'a [u8]>,
    ) -> Result<()> {
        let (kind, scheme, id, _) = k.components();
        match kind {
            WALLET => {
                let wallet: WalletRecord = decode(bytes, WALLET_CAP)?;
                if wallet.next_load != 0 {
                    lookup(&key(REGISTRATION, scheme, wallet.asset)).ok_or(Error::Unavailable)?;
                    let bucket = self.balances.entry((scheme, wallet.asset)).or_default();
                    bucket.expected_loads = bucket
                        .expected_loads
                        .checked_add(wallet.next_load)
                        .ok_or(Error::Overflow)?;
                }
            }
            super::event_evidence::KIND => {
                self.event_paths = self.event_paths.checked_add(1).ok_or(Error::Overflow)?;
            }
            ISSUANCE => {
                let value: Issuance = decode(bytes, bytes.len())?;
                let bucket = self
                    .balances
                    .entry((scheme, value.body.asset_digest))
                    .or_default();
                bucket.issued_loads = bucket.issued_loads.checked_add(1).ok_or(Error::Overflow)?;
                bucket.funded.add(value.body.amount)?;
            }
            UNLOAD | FEE => {
                self.payouts += 1;
                let Some(encoded) = lookup(&payout_link(k)?) else {
                    return Ok(());
                };
                let link: Attribution = decode(encoded, MAX_ROW)?;
                let encoded =
                    lookup(&key(REGISTRATION, scheme, link.asset)).ok_or(Error::Unavailable)?;
                let registered: Registration = decode(encoded, encoded.len())?;
                registered.require(&scheme, &link.asset)?;
                if reserve_key(&custody::reserve_id(&registered))?
                    .components()
                    .2
                    != link.reserve
                {
                    return Err(Error::Binding);
                }
                let payout: KagemushaWalletPayoutRecordV1 = decode(bytes, PAYOUT_CAP)?;
                if replay_digest(&scheme, &link.asset, &link.reserve, &payout)? != link.replay {
                    return Err(Error::Binding);
                }
                self.balances
                    .entry((scheme, link.asset))
                    .or_default()
                    .discharged
                    .add(payout.amount)?;
                self.attributed += 1;
            }
            PAID_UNLOAD | PAID_FEE => self.rows += 1,
            OUTSTANDING => {
                self.balances.entry((scheme, id)).or_default().remaining =
                    Some(decode(bytes, MAX_ROW)?)
            }
            POSITIVE => self.count = Some(decode(bytes, MAX_ROW)?),
            _ => {}
        }
        Ok(())
    }
    pub(super) fn finish(self) -> Result<()> {
        // An issuance requires its wallet and event path. Check the reverse
        // counts even without an index, before treating a cut as unfunded.
        let loads = self.balances.values().try_fold(0u128, |total, bucket| {
            if bucket.issued_loads != bucket.expected_loads {
                return Err(Error::Binding);
            }
            total
                .checked_add(bucket.issued_loads)
                .ok_or(Error::Overflow)
        })?;
        if loads != self.event_paths {
            return Err(Error::Binding);
        }
        if self.count.is_none()
            && self.rows == 0
            && self.balances.values().all(|b| b.remaining.is_none())
        {
            return Ok(());
        }
        if self.balances.is_empty() || self.rows != self.payouts || self.rows != self.attributed {
            return Err(Error::Binding);
        }
        let mut positive = 0u64;
        for mut bucket in self.balances.into_values() {
            let remaining = bucket.remaining.ok_or(Error::Unavailable)?;
            bucket.discharged.add(remaining)?;
            if bucket.funded == Sum::default() || bucket.funded != bucket.discharged {
                return Err(Error::Binding);
            }
            if remaining != 0 {
                positive = positive.checked_add(1).ok_or(Error::Overflow)?;
            }
        }
        if self.count != Some(positive) {
            return Err(Error::Binding);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn substitute_reserve(record: &[u8]) -> Vec<u8> {
    let mut link: Attribution = decode(record, MAX_ROW).unwrap();
    link.reserve[0] ^= 1;
    encode(&link).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gross_discharge_and_fee_share_the_funded_value_once() {
        let fee = KagemushaWalletPayoutKeyV1::Fee([1; 32]);
        let unload = KagemushaWalletPayoutKeyV1::Unload([1; 32]);
        assert_ne!(
            payout_link(&fee.ledger_key([2; 32])).unwrap(),
            payout_link(&unload.ledger_key([2; 32])).unwrap()
        );
        let (loaded, count) = change(0, 0, true, 100).unwrap();
        assert_eq!(count, 1);
        let (partial, count) = change(loaded, count, false, 97).unwrap();
        assert_eq!((partial, count), (3, 1));
        let restored = decode::<u128>(&encode(&partial).unwrap(), MAX_ROW).unwrap();
        assert_eq!(restored, partial);
        assert!(matches!(
            change(restored, count, false, 4),
            Err(Error::InsufficientFunds)
        ));
        assert!(matches!(change(restored, 0, false, 3), Err(Error::Binding)));
        let (drained, count) = change(restored, count, false, 3).unwrap();
        assert_eq!((drained, count), (0, 0));
        assert!(matches!(
            change(u128::MAX, 1, true, 1),
            Err(Error::Overflow)
        ));
        assert!(matches!(
            change(drained, u64::MAX, true, 1),
            Err(Error::Overflow)
        ));
        assert!(matches!(
            change(drained, count, true, 0),
            Err(Error::Binding)
        ));
        let mut lifetime = Sum::default();
        lifetime.add(u128::MAX).unwrap();
        lifetime.add(1).unwrap();
        assert_eq!((lifetime.0, lifetime.1), (1, 0));
    }

    #[test]
    fn last_fee_stays_with_its_registration_after_another_reserve_drains() {
        let (a, count) = change(0, 0, true, 100).unwrap();
        let (b, count) = change(0, count, true, 5).unwrap();
        assert_eq!(count, 2);
        let (a, count) = change(a, count, false, 97).unwrap();
        assert_eq!((a, count), (3, 2));
        let (b, count) = change(b, count, false, 5).unwrap();
        assert_eq!((b, count), (0, 1));

        // A fee credit remains in A. The same root-wide totals could be
        // reported by moving its three units to the drained registration B.
        let restore = |other, remaining_a, remaining_b, count, paid: bool| {
            let payouts = 2 + usize::from(paid);
            let mut cut = Reconstruction {
                event_paths: 2,
                count: Some(count),
                payouts,
                rows: payouts,
                attributed: payouts,
                ..Reconstruction::default()
            };
            let first = ([1; 32], [2; 32]);
            for (key, load, unload, remaining) in
                [(first, 100, 97, remaining_a), (other, 5, 5, remaining_b)]
            {
                let bucket = cut.balances.entry(key).or_default();
                bucket.expected_loads = 1;
                bucket.issued_loads = 1;
                bucket.funded.add(load).unwrap();
                bucket.discharged.add(unload).unwrap();
                if paid && key == first {
                    bucket.discharged.add(3).unwrap();
                }
                bucket.remaining = Some(remaining);
            }
            cut.finish()
        };
        let (after, drained) = change(a, count, false, 3).unwrap();
        assert_eq!((after, drained), (0, 0));
        // Distinguish two assets of one scheme and one asset under two schemes.
        for other in [([1; 32], [3; 32]), ([3; 32], [2; 32])] {
            restore(other, a, b, count, false).unwrap();
            assert!(restore(other, b, a, count, false).is_err());
            assert!(restore(other, a, b, drained, false).is_err());
            assert!(restore(other, after, b, drained, false).is_err());
            restore(other, after, b, drained, true).unwrap();
            assert!(restore(other, after, b, count, true).is_err());
        }
    }

    #[test]
    fn restoration_compares_turnover_above_a_single_balance() {
        // Two Loads with an intervening Unload can turn over more than
        // u128::MAX while the reserve balance never overflows.
        let (full, count) = change(0, 0, true, u128::MAX).unwrap();
        let (partial, count) = change(full, count, false, u128::MAX - 3).unwrap();
        let (current, count) = change(partial, count, true, 4).unwrap();
        assert_eq!((current, count), (7, 1));
        let restore = |paid, remaining| {
            let mut cut = Reconstruction {
                count: Some(count),
                event_paths: 2,
                payouts: 1,
                attributed: 1,
                rows: 1,
                ..Reconstruction::default()
            };
            let bucket = cut.balances.entry(([1; 32], [2; 32])).or_default();
            bucket.expected_loads = 2;
            bucket.issued_loads = 2;
            bucket.funded.add(full).unwrap();
            bucket.funded.add(4).unwrap();
            bucket.discharged.add(paid).unwrap();
            bucket.remaining = Some(remaining);
            cut.finish()
        };
        restore(u128::MAX - 3, current).unwrap();
        // The lower 128 bits still agree. The missing carry must reject the cut.
        assert!(restore(1, 2).is_err());
    }
}
