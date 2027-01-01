//! Signed fixed-base combs for repeated verification with a public key.
//!
//! All indices and branches depend only on public verification inputs. For
//! related signed-comb geometry, see [Owens et al.](https://par.nsf.gov/servlets/purl/10586515).

use std::{
    cell::RefCell,
    sync::{LazyLock, Mutex},
};

use curve25519_dalek::{
    constants::ED25519_BASEPOINT_POINT, edwards::EdwardsPoint, scalar::Scalar, traits::Identity,
};
use hex_literal::hex;
use iroha_allocation::shared::Shared;

const ORDER: [u8; 32] = hex!("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
const WARMUP: u8 = 8;
const KEY_LIMIT: usize = 64;
// Give each resident a chance to warm up over one full cache's worth of
// successful verifications per warmup step. A signer that disappears can
// delay replacement for at most this many subsequent valid equations.
const RETENTION: u64 = KEY_LIMIT as u64 * WARMUP as u64;

/// Use q = x for odd x and q = x + L otherwise. Both represent x for a
/// prime-order point, and q < 2L fits in 254 bits. Transpose (q-1)/2 into
/// 16 row digits with 16 columns spaced 16 bits apart.
fn comb_digits(scalar: &Scalar) -> [u16; 16] {
    let mut q = scalar.to_bytes();
    if q[0] & 1 == 0 {
        let mut carry = 0_u16;
        for (byte, order) in q.iter_mut().zip(ORDER) {
            carry += u16::from(*byte) + u16::from(order);
            *byte = carry as u8;
            carry >>= 8;
        }
    }
    let mut carry = 0;
    for byte in q.iter_mut().rev() {
        let next = *byte << 7;
        *byte = (*byte >> 1) | carry;
        carry = next;
    }
    std::array::from_fn(|row| {
        let mut digit = 0;
        for col in 0..16 {
            let bit = (q[2 * col + row / 8] >> (row % 8)) & 1;
            digit |= u16::from(bit) << col;
        }
        digit
    })
}

/// Build the signed tables for C_j = [2^(16j)]P and append C_15 once.
fn build_table(base: EdwardsPoint, widths: &[usize]) -> Option<Box<[EdwardsPoint]>> {
    let mut columns = [base; 16];
    for i in 1..16 {
        let mut column = columns[i - 1];
        for _ in 0..5 {
            column = column.mul_by_cofactor();
        }
        columns[i] = column + column;
    }
    let size: usize = widths.iter().map(|width| 1 << (width - 1)).sum();
    let mut points = Vec::new();
    points.try_reserve_exact(size + 1).ok()?;
    append_groups(&mut points, &columns, widths);
    points.push(columns[15]);
    Some(points.into_boxed_slice())
}

/// Append signed groups to pre-reserved storage. A digit selects
/// D(d) = sum_j (2*d_j - 1) C_j. Since D(!d) = -D(d), store only
/// entries with the high bit clear.
fn append_groups(points: &mut Vec<EdwardsPoint>, columns: &[EdwardsPoint; 16], widths: &[usize]) {
    let mut rest = &columns[..];
    for &width in widths {
        let (group, next) = rest.split_at(width);
        rest = next;
        let start = points.len();
        points.push(
            group
                .iter()
                .fold(EdwardsPoint::identity(), |sum, c| sum - c),
        );
        for c in &group[..width - 1] {
            let twice = c + c;
            for i in start..points.len() {
                points.push(points[i] + twice);
            }
        }
    }
    debug_assert!(rest.is_empty());
}

/// The ordinary B table is also the low half of a folded run.
fn base_table() -> Option<&'static [EdwardsPoint]> {
    /// Allocate the low basepoint groups at most once across all workers.
    static BASE: LazyLock<Option<Box<[EdwardsPoint]>>> =
        LazyLock::new(|| build_table(ED25519_BASEPOINT_POINT, &[8, 8]));
    BASE.as_deref()
}

#[inline]
fn add_digit(acc: EdwardsPoint, table: &[EdwardsPoint], digit: u16) -> EdwardsPoint {
    let digit = usize::from(digit);
    let sign = table.len();
    if digit & sign == 0 {
        acc + table[digit & (sign - 1)]
    } else {
        acc - table[!digit & (sign - 1)]
    }
}

pub(super) struct Comb {
    key: Box<[EdwardsPoint]>,
    base: &'static [EdwardsPoint],
}

impl Comb {
    /// Construct the original compact key groups against the shared basepoint.
    pub(super) fn try_new(base: EdwardsPoint) -> Option<Self> {
        // Three smaller tables cost only 16+16+32 entries per public key.
        // The two wider tables for B are shared across all keys and threads.
        Some(Self {
            base: base_table()?,
            key: build_table(base, &[5, 5, 6])?,
        })
    }

    pub(super) fn double_scalar(&self, h: &Scalar, s: &Scalar) -> EdwardsPoint {
        let base = self.base;
        let key = &self.key;
        let h = comb_digits(h);
        let s = comb_digits(s);
        // Signed rows sum to [q - 2^256]P. Starting at C_15 restores
        // [2^256]P after the 16 doublings for both operands.
        let mut acc = key[64] + base[256];
        for row in (0..16).rev() {
            acc = add_digit(acc + acc, &key[..16], h[row]);
            acc = add_digit(acc, &key[16..32], h[row] >> 5);
            acc = add_digit(acc, &key[32..64], h[row] >> 10);
            acc = add_digit(acc, &base[..128], s[row]);
            acc = add_digit(acc, &base[128..256], s[row] >> 8);
        }
        acc
    }
}

/// Double eight times using Dalek's three-doubling cofactor operation.
/// This shifts a precomputation column only. The final equation is uncofactored.
#[inline]
fn shift_eight(point: EdwardsPoint) -> EdwardsPoint {
    let point = point.mul_by_cofactor().mul_by_cofactor();
    let point = point + point;
    point + point
}

/// Add one signed row split into two independent eight-column groups.
#[inline]
fn add_row(acc: EdwardsPoint, table: &[EdwardsPoint], digit: u16) -> EdwardsPoint {
    let acc = add_digit(acc, &table[..128], digit);
    add_digit(acc, &table[128..256], digit >> 8)
}

/// Temporary verification tables for a run of one public key. These never
/// enter the individual verifier's retained table cache or directory.
pub(super) enum RunComb {
    /// Keep the smaller setup cost for short runs.
    Compact(Comb),
    /// One key table with two halves, and two shared basepoint tables.
    Folded {
        /// Low and shifted groups of -A followed by the first accumulator.
        key: Box<[EdwardsPoint]>,
        /// Low groups of B, also used by the individual verifier.
        base: &'static [EdwardsPoint],
        /// Groups of [256]B, common to all folded runs.
        shifted: &'static [EdwardsPoint],
    },
}

impl RunComb {
    /// Reserve one key table. At 64 inputs the extra 448 table entries cost
    /// seven additions per input against 26 saved in the evaluation loop.
    pub(super) fn try_new(negative_key: EdwardsPoint, count: usize) -> Option<Self> {
        /// Only folded runs need this second process-wide basepoint table.
        static SHIFTED: LazyLock<Option<Box<[EdwardsPoint]>>> =
            LazyLock::new(|| build_table(shift_eight(ED25519_BASEPOINT_POINT), &[8, 8]));
        if count < 64 {
            return Comb::try_new(negative_key).map(Self::Compact);
        }
        let base = base_table()?;
        let shifted = SHIFTED.as_deref()?;
        let mut key = Vec::new();
        key.try_reserve_exact(513).ok()?;
        // Interleave the two ladders so each of the 31 eight-bit shifts is
        // computed only once. The same digit transpose serves both shapes.
        let mut low = [negative_key; 16];
        let mut high = [negative_key; 16];
        high[0] = shift_eight(negative_key);
        for i in 1..16 {
            low[i] = shift_eight(high[i - 1]);
            high[i] = shift_eight(low[i]);
        }
        append_groups(&mut key, &low, &[8, 8]);
        append_groups(&mut key, &high, &[8, 8]);
        // Each scalar's signed digits subtract 2^256. The top shifted
        // column has weight 2^248. Double the combined correction once
        // here and seven more times between the eight rows.
        let correction = high[15] + shifted[256];
        key.push(correction + correction);
        Some(Self::Folded {
            key: key.into_boxed_slice(),
            base,
            shifted,
        })
    }

    /// Evaluate the same public verification equation with independent
    /// scalars per signature. Row r+8 contributes 256 times row r's weight,
    /// so the shifted table lets both rows use the same doubling.
    pub(super) fn double_scalar(&self, h: &Scalar, s: &Scalar) -> EdwardsPoint {
        let (key, base, shifted) = match self {
            Self::Compact(comb) => return comb.double_scalar(h, s),
            Self::Folded { key, base, shifted } => (key, *base, *shifted),
        };
        let h = comb_digits(h);
        let s = comb_digits(s);
        let mut acc = key[512];
        for row in (0..8).rev() {
            if row != 7 {
                acc = acc + acc;
            }
            acc = add_row(acc, &key[..256], h[row]);
            acc = add_row(acc, &key[256..512], h[row + 8]);
            acc = add_row(acc, base, s[row]);
            acc = add_row(acc, shifted, s[row + 8]);
        }
        acc
    }
}

// The directory owns one extra reference only while the publishing worker
// retains this exact table. Lookups borrow precomputation, never a verdict.
type Table = Shared<Comb, ()>;
const WAYS: usize = 4;
type Bank = Mutex<[Option<([u8; 32], Table)>; WAYS]>;
static DIRECTORY: [Bank; KEY_LIMIT] = [const { Mutex::new([const { None }; WAYS]) }; KEY_LIMIT];

fn bank(key: &[u8; 32]) -> &'static Bank {
    &DIRECTORY[usize::from(key[0]) % DIRECTORY.len()]
}

fn borrow_hot(bank: &Bank, key: &[u8; 32]) -> Option<Table> {
    let slots = bank.try_lock().ok()?;
    slots
        .iter()
        .flatten()
        .find(|(k, _)| k == key)
        .map(|(_, table)| table.clone())
}

// Only a successful insertion grants removal rights. Even a second worker
// that retains the same table after warmup cannot retire the publisher.
struct HotTable {
    table: Table,
    publisher: Option<&'static Bank>,
}

impl HotTable {
    fn promote(
        bank: &'static Bank,
        key: &[u8; 32],
        point: &EdwardsPoint,
        borrowed: Option<Table>,
    ) -> Option<Self> {
        let table = match borrowed {
            Some(table) => table,
            None => Table::try_new(Comb::try_new(-point)?, ()).ok()?,
        };
        let mut hot = Self {
            table,
            publisher: None,
        };
        if let Ok(mut slots) = bank.try_lock()
            && !slots.iter().flatten().any(|(k, _)| k == key)
            && let Some(slot) = slots.iter_mut().find(|slot| slot.is_none())
        {
            *slot = Some((*key, hot.table.clone()));
            hot.publisher = Some(bank);
        }
        Some(hot)
    }
}

impl Drop for HotTable {
    fn drop(&mut self) {
        let Some(bank) = self.publisher else { return };
        // Only eviction or thread exit waits for the bank. No bank lock
        // spans another lock, curve work, allocation or final release.
        let retired = {
            let mut slots = bank
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slots
                .iter_mut()
                .find(|slot| {
                    slot.as_ref()
                        .is_some_and(|(_, table)| Table::ptr_eq(table, &self.table))
                })
                .and_then(Option::take)
        };
        drop(retired);
    }
}

struct RepeatedKey {
    bytes: [u8; 32],
    // Above WARMUP, count consecutive returns within one cache sweep.
    successes: u8,
    last_used: u64,
    hot: Option<HotTable>,
}

// Keep warmup counters across interleaved signers. Only successful equations
// occupy a slot or refresh it. At most 64 × 65 points (650 KiB with 160-byte
// points) are retained per thread, allocated lazily after warmup.
struct RepeatedKeys {
    tick: u64,
    slots: [Option<RepeatedKey>; KEY_LIMIT],
}

impl RepeatedKeys {
    const EMPTY: Self = Self {
        tick: 0,
        slots: [const { None }; KEY_LIMIT],
    };
}

thread_local! {
    static REPEATED: RefCell<RepeatedKeys> = const { RefCell::new(RepeatedKeys::EMPTY) };
}

/// Stack-only equation for one-off keys and verification without retained tables.
/// Keep the variable-base multiplication and its temporaries off the hot path.
#[inline(never)]
pub(super) fn matches_direct(point: &EdwardsPoint, h: &Scalar, s: &Scalar, r: &[u8; 32]) -> bool {
    EdwardsPoint::vartime_double_scalar_mul_basepoint(h, &-point, s)
        .compress()
        .as_bytes()
        == r
}

/// Compare the uncofactored equation. Use the original double-scalar kernel
/// until enough successful verifications amortize precomputation for this key.
pub(super) fn matches(
    key: &[u8; 32],
    point: &EdwardsPoint,
    h: &Scalar,
    s: &Scalar,
    r: &[u8; 32],
) -> bool {
    REPEATED.with_borrow_mut(|cache| {
        let slot = cache
            .slots
            .iter_mut()
            .flatten()
            .find(|entry| &entry.bytes == key);
        let local = slot.as_ref().and_then(|entry| entry.hot.as_ref());
        let borrowed = if local.is_none() {
            borrow_hot(bank(key), key)
        } else {
            None
        };
        let valid = if let Some(comb) = local.map(|hot| &hot.table).or(borrowed.as_ref()) {
            comb.double_scalar(h, s).compress().as_bytes() == r
        } else {
            matches_direct(point, h, s, r)
        };
        if !valid {
            return false;
        }

        cache.tick = cache.tick.wrapping_add(1);
        let age = |entry: &RepeatedKey| cache.tick.wrapping_sub(entry.last_used);
        if let Some(entry) = slot {
            if entry.successes < WARMUP {
                entry.successes += 1;
                if entry.successes == WARMUP {
                    entry.hot = HotTable::promote(bank(key), key, point, borrowed);
                }
            } else if age(entry) <= KEY_LIMIT as u64 {
                entry.successes = entry.successes.saturating_add(1);
            } else {
                entry.successes = WARMUP;
            }
            entry.last_used = cache.tick;
        } else {
            // Immediate LRU replacement never warms a single table on a cyclic
            // stream one key wider than the cache. Protect a working subset
            // while it recurs. A miss already checked its exact equation above.
            let victim = cache
                .slots
                .iter_mut()
                .min_by_key(|slot| slot.as_ref().map(|entry| std::cmp::Reverse(age(entry))))
                .expect("nonempty comb cache");
            // A resident returning every sweep for another full warmup likely
            // belongs to a small working set. Replace it sooner if that set
            // changes. Keep one sweep of grace against an isolated new key.
            if victim.as_ref().is_some_and(|entry| {
                let limit = if entry.successes >= 2 * WARMUP {
                    KEY_LIMIT as u64
                } else {
                    RETENTION
                };
                age(entry) <= limit
            }) {
                return true;
            }
            *victim = Some(RepeatedKey {
                bytes: *key,
                successes: 1,
                last_used: cache.tick,
                hot: None,
            });
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};

    #[test]
    fn borrowed_table_is_bound_to_the_full_key_and_publisher_lifetime() {
        static BANK: Bank = Mutex::new([const { None }; WAYS]);
        let point = ED25519_BASEPOINT_POINT;
        let key = point.compress().to_bytes();
        let other = (-point).compress().to_bytes();
        assert!(std::ptr::eq(bank(&key), bank(&other)));

        let owner = HotTable::promote(&BANK, &key, &point, None).unwrap();
        assert!(borrow_hot(&BANK, &other).is_none());
        let borrowed =
            crate::test_allocations::without_allocations(|| borrow_hot(&BANK, &key).unwrap());
        assert!(Table::ptr_eq(&owner.table, &borrowed));
        let local = HotTable::promote(&BANK, &key, &point, Some(borrowed)).unwrap();
        assert!(local.publisher.is_none());
        assert!(Table::ptr_eq(&owner.table, &local.table));

        drop(owner);
        assert!(borrow_hot(&BANK, &key).is_none());
        let replacement = HotTable::promote(&BANK, &key, &point, None).unwrap();
        assert!(!Table::ptr_eq(&replacement.table, &local.table));
        assert_eq!(
            local.table.double_scalar(&Scalar::ONE, &Scalar::ONE),
            EdwardsPoint::identity()
        );
        drop(local);
        assert!(Table::ptr_eq(
            &replacement.table,
            &borrow_hot(&BANK, &key).unwrap()
        ));
        drop(replacement);
        assert!(borrow_hot(&BANK, &key).is_none());
    }

    #[test]
    fn busy_or_full_directory_keeps_local_tables_and_recovers_poisoned_removal() {
        static BANK: Bank = Mutex::new([const { None }; WAYS]);
        let point = ED25519_BASEPOINT_POINT;
        let key = point.compress().to_bytes();
        let owner = HotTable::promote(&BANK, &key, &point, None).unwrap();
        let borrowed = borrow_hot(&BANK, &key);
        {
            let _busy = BANK.lock().unwrap();
            assert!(borrow_hot(&BANK, &key).is_none());
            let local = HotTable::promote(&BANK, &key, &point, borrowed).unwrap();
            assert!(local.publisher.is_none());
        }
        let residents: Vec<_> = (2..=WAYS + 1)
            .map(|n| {
                let p = point * Scalar::from(n as u64);
                HotTable::promote(&BANK, &p.compress().to_bytes(), &p, None).unwrap()
            })
            .collect();
        assert!(
            residents[..WAYS - 1]
                .iter()
                .all(|hot| hot.publisher.is_some())
        );
        assert!(residents[WAYS - 1].publisher.is_none());
        assert!(
            std::panic::catch_unwind(|| {
                let _guard = BANK.lock().unwrap();
                panic!("poison the isolated test bank");
            })
            .is_err()
        );
        drop(residents);
        drop(owner);
        assert!(
            BANK.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn denied_table_control_allocation_does_not_change_verification() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        let point = ED25519_BASEPOINT_POINT * Scalar::from(0x2357_u64);
        let key = point.compress().to_bytes();
        let r = (ED25519_BASEPOINT_POINT - point).compress().to_bytes();
        let check = || matches(&key, &point, &Scalar::ONE, &Scalar::ONE, &r);
        for _ in 1..WARMUP {
            assert!(check());
        }
        assert!(crate::test_allocations::with_allocation_failure(
            Table::layout().size(),
            check
        ));
        REPEATED.with_borrow(|cache| {
            let entry = cache
                .slots
                .iter()
                .flatten()
                .find(|e| e.bytes == key)
                .unwrap();
            assert_eq!(entry.successes, WARMUP);
            assert!(entry.hot.is_none());
        });
        assert!(check());
        assert!(!matches(&key, &point, &Scalar::ONE, &Scalar::ZERO, &r));
    }

    /// Both run shapes must evaluate exactly the same point as direct multiplication.
    #[test]
    fn signed_combs_match_dalek_at_scalar_boundaries_and_randomly() {
        let point = ED25519_BASEPOINT_POINT * Scalar::from(12345_u64);
        let compact = RunComb::try_new(-point, 63).unwrap();
        let folded = RunComb::try_new(-point, 64).unwrap();
        assert!(matches!(&compact, RunComb::Compact(_)));
        assert!(matches!(&folded, RunComb::Folded { .. }));
        crate::test_allocations::with_allocation_failure(
            std::mem::size_of::<[EdwardsPoint; 513]>(),
            || assert!(RunComb::try_new(-point, 64).is_none()),
        );
        let mut scalars = vec![Scalar::ZERO, Scalar::ONE, -Scalar::ONE, Scalar::from(2u8)];
        for bit in 0..253 {
            let mut bytes = [0; 32];
            bytes[bit / 8] = 1 << (bit % 8);
            scalars.push(Scalar::from_bytes_mod_order(bytes));
        }
        let mut rng = rand_chacha::ChaCha20Rng::from_seed([0x93; 32]);
        for _ in 0..256 {
            let mut wide = [0; 64];
            rng.fill_bytes(&mut wide);
            scalars.push(Scalar::from_bytes_mod_order_wide(&wide));
        }
        for (h, s) in scalars.iter().zip(scalars.iter().rev()) {
            let expected = EdwardsPoint::vartime_double_scalar_mul_basepoint(h, &-point, s);
            assert_eq!(compact.double_scalar(h, s), expected);
            assert_eq!(folded.double_scalar(h, s), expected);
        }
    }

    #[test]
    fn repeated_key_rejects_mismatches_before_and_after_warming() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        let s = Scalar::from(17_u8);
        let h = Scalar::from(23_u8);
        for (n, already_hot) in [(9_u8, false), (11, false), (9, true)] {
            let point = ED25519_BASEPOINT_POINT * Scalar::from(n);
            let key = point.compress().to_bytes();
            let r_bytes = EdwardsPoint::vartime_double_scalar_mul_basepoint(&h, &-point, &s)
                .compress()
                .to_bytes();
            for _ in 0..WARMUP {
                assert!(!matches(&key, &point, &h, &(s + Scalar::ONE), &r_bytes));
            }
            let hot = || {
                REPEATED.with_borrow(|cache| {
                    cache
                        .slots
                        .iter()
                        .flatten()
                        .any(|entry| entry.bytes == key && entry.hot.is_some())
                })
            };
            assert_eq!(hot(), already_hot);
            for _ in 0..WARMUP + 2 {
                assert!(!matches(&key, &point, &h, &(s + Scalar::ONE), &r_bytes));
                assert!(matches(&key, &point, &h, &s, &r_bytes));
            }
            assert!(hot());
        }
    }

    #[test]
    fn interleaved_keys_warm_independently_and_evict_only_on_success() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        // Opposite points differ only in the last bit of the encoded key.
        let points = [ED25519_BASEPOINT_POINT, -ED25519_BASEPOINT_POINT];
        let keys = points.map(|point| point.compress().to_bytes());
        let challenge = Scalar::from(37_u8);
        let scalar = Scalar::from(71_u8);
        let expected = points.map(|point| {
            EdwardsPoint::vartime_double_scalar_mul_basepoint(&challenge, &-point, &scalar)
                .compress()
                .to_bytes()
        });
        let check = |index: usize, proof: usize| {
            matches(
                &keys[index],
                &points[index],
                &challenge,
                &scalar,
                &expected[proof],
            )
        };
        for _ in 0..WARMUP {
            assert!(check(0, 0));
            assert!(check(1, 1));
        }
        let hot = |index: usize| {
            REPEATED.with_borrow(|cache| {
                cache
                    .slots
                    .iter()
                    .flatten()
                    .any(|entry| entry.bytes == keys[index] && entry.hot.is_some())
            })
        };
        assert!(hot(0) && hot(1));
        assert!(!check(0, 1));
        assert!(check(0, 0));
        assert!(!check(1, 0));

        // Fill every other slot. The two tables survive the first full
        // sweep, then only the older ages out on the next eligible miss.
        for n in 2..=RETENTION + 1 {
            let point = ED25519_BASEPOINT_POINT * Scalar::from(n);
            let key = point.compress().to_bytes();
            let commitment = (ED25519_BASEPOINT_POINT * scalar - point * challenge)
                .compress()
                .to_bytes();
            assert!(matches(&key, &point, &challenge, &scalar, &commitment));
            assert!(hot(0));
            assert_eq!(hot(1), n <= RETENTION);
        }
        assert!(check(0, 0));
        assert!(check(1, 1));
        assert!(!hot(1));
    }

    #[test]
    fn frequent_signers_get_one_sweep_of_grace_during_turnover() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        // h = s = 1 gives the public equation R = B - A.
        let cases: Vec<_> = (2..2 + 2 * KEY_LIMIT)
            .map(|n| {
                let point = ED25519_BASEPOINT_POINT * Scalar::from(n as u64);
                let r = (ED25519_BASEPOINT_POINT - point).compress().to_bytes();
                (point.compress().to_bytes(), point, r)
            })
            .collect();
        let check = |index: usize| {
            let (key, point, r) = &cases[index];
            assert!(matches(key, point, &Scalar::ONE, &Scalar::ONE, r));
        };
        let resident = |index: usize| {
            REPEATED.with_borrow(|cache| {
                cache
                    .slots
                    .iter()
                    .flatten()
                    .find(|entry| entry.bytes == cases[index].0)
                    .map(|entry| (entry.successes, entry.hot.is_some()))
            })
        };
        for _ in 0..2 * WARMUP {
            for index in 0..KEY_LIMIT {
                check(index);
            }
        }
        // A new signer at age KEY_LIMIT cannot displace the oldest.
        check(KEY_LIMIT);
        assert_eq!(resident(KEY_LIMIT), None);
        assert_eq!(resident(0), Some((2 * WARMUP, true)));
        // Returning one check late restores the longer grace without
        // discarding the table. All other old signers leave at age 65.
        check(0);
        assert_eq!(resident(0), Some((WARMUP, true)));
        for index in 1..KEY_LIMIT {
            let incoming = KEY_LIMIT + index - 1;
            check(incoming);
            assert_eq!(resident(index), None);
            assert_eq!(resident(incoming), Some((1, false)));
        }
        check(2 * KEY_LIMIT - 1);
        check(2 * KEY_LIMIT - 1);
        assert_eq!(resident(0), Some((WARMUP, true)));
        assert_eq!(resident(2 * KEY_LIMIT - 1), None);
    }

    #[test]
    fn twice_as_many_signers_as_slots_warm_a_bounded_subset_across_tick_wrap() {
        REPEATED.with_borrow_mut(|cache| {
            *cache = RepeatedKeys::EMPTY;
            cache.tick = u64::MAX - KEY_LIMIT as u64;
        });
        let challenge = Scalar::from(37_u8);
        let scalar = Scalar::from(71_u8);
        let cases: Vec<_> = (1..=2 * KEY_LIMIT)
            .map(|n| {
                let point = ED25519_BASEPOINT_POINT * Scalar::from(n as u64);
                let commitment = (ED25519_BASEPOINT_POINT * scalar - point * challenge)
                    .compress()
                    .to_bytes();
                (point.compress().to_bytes(), point, commitment)
            })
            .collect();
        for _ in 0..WARMUP {
            for (key, point, commitment) in &cases {
                assert!(matches(key, point, &challenge, &scalar, commitment));
            }
        }
        REPEATED.with_borrow(|cache| {
            for (slot, (key, _, _)) in cache.slots.iter().zip(&cases) {
                let entry = slot.as_ref().expect("resident signer");
                assert_eq!(&entry.bytes, key);
                assert!(entry.hot.is_some());
            }
        });
        // Neither a hot resident nor an uncached signer can use a different
        // scalar. A failed equation does not advance the replacement clock.
        let tick = REPEATED.with_borrow(|cache| cache.tick);
        for (key, point, commitment) in &cases {
            assert!(!matches(
                key,
                point,
                &challenge,
                &(scalar + Scalar::ONE),
                commitment
            ));
        }
        assert_eq!(REPEATED.with_borrow(|cache| cache.tick), tick);
    }
}
