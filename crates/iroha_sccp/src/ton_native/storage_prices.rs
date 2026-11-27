//! Current TON storage prices (`ConfigParam 18`) of one masterchain block (§5.3.5).
//!
//! A deployment client funds the minter's `MINTER_FLOOR` before the minter exists, so it prices
//! the floor exactly as the minter's `GETSTORAGEFEE` will: from the `StoragePrices` entry with
//! the greatest `utime_since` not after the block time. The block is the caller's independently
//! selected liteserver observation; opening its header and configuration proofs binds the
//! prices to that block's root hash but does not establish TON finality.

use super::*;

/// `ConfigParam` index of the storage prices.
const TON_CONFIG_STORAGE_PRICES: u32 = 18;
/// `storage_prices#cc` constructor tag.
const TON_STORAGE_PRICES_TAG: u64 = 0xcc;
/// Entries of `ConfigParam 18` a reader accepts; the network keeps only a handful.
const TON_MAX_STORAGE_PRICE_ENTRIES: usize = 64;

/// One `StoragePrices` entry of `ConfigParam 18`, selected for a masterchain block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TonStoragePricesV1 {
    /// Generation time of the masterchain block whose configuration was read (seconds).
    pub block_gen_utime: u32,
    /// `utime_since` of the selected entry: the newest one not after `block_gen_utime`.
    pub utime_since: u32,
    /// Basechain price per bit and 2^16 seconds (nanotons).
    pub bit_price_ps: u64,
    /// Basechain price per cell and 2^16 seconds (nanotons).
    pub cell_price_ps: u64,
    /// Masterchain price per bit and 2^16 seconds (nanotons).
    pub mc_bit_price_ps: u64,
    /// Masterchain price per cell and 2^16 seconds (nanotons).
    pub mc_cell_price_ps: u64,
}

/// Open the storage prices in force at masterchain block `block_id` of `network`.
///
/// `header_proof` must open the block's `state_update` (liteserver `getBlockHeader` mode 1) and
/// `config_proof` must be the `getConfigParams` proof of parameter 18 at the same block. Both
/// are canonicalized first, so raw liteserver bytes are accepted.
///
/// # Errors
///
/// Fails closed on a header of another network or block, a proof that does not open the
/// block's state, a missing or malformed `ConfigParam 18`, or no entry in force at the block.
pub fn ton_open_storage_prices(
    network: SccpNetworkV1,
    block_id: TonBlockIdExtV1,
    header_proof: &[u8],
    config_proof: &[u8],
) -> Result<TonStoragePricesV1, TonNativeSourceError> {
    let header_proof =
        ton_canonical_boc_v1(header_proof).ok_or(TonNativeSourceError::InvalidBoc)?;
    let config_proof =
        ton_canonical_boc_v1(config_proof).ok_or(TonNativeSourceError::InvalidBoc)?;
    let (header, _) = ton_open_masterchain_block(network, block_id, &header_proof, None)?;
    let state_hash = header
        .new_state_hash
        .ok_or(TonNativeSourceError::BrokenMasterchainLink)?;
    storage_prices_in_state(network, &state_hash, &config_proof, header.gen_utime)
}

/// Select the `ConfigParam 18` entry in force at `now` from a canonical masterchain state proof
/// rooted at `state_hash`.
fn storage_prices_in_state(
    network: SccpNetworkV1,
    state_hash: &H256,
    config_proof: &[u8],
    now: u32,
) -> Result<TonStoragePricesV1, TonNativeSourceError> {
    let invalid = TonNativeSourceError::InvalidBoc;
    let (boc, _computed, root) =
        ton_open_canonical_with(config_proof, state_hash, &Memory::detached())?;
    let extra = ton_mc_state_extra(network, &boc, root).ok_or(invalid)?;
    let mut reader = TonBitReader::new(boc.cells.get(extra).ok_or(invalid)?).ok_or(invalid)?;
    if reader.read_u64(16) != Some(u64::from(TON_MC_STATE_EXTRA_CONSTRUCTOR)) {
        return Err(invalid);
    }
    if reader.read_bit().ok_or(invalid)? {
        reader.read_ref().ok_or(invalid)?; // shard_hashes
    }
    reader.read_h256().ok_or(invalid)?; // config address
    let dictionary = reader.read_ref().ok_or(invalid)?;
    let prices = ton_hashmap_ref_value(
        &boc,
        dictionary,
        &TON_CONFIG_STORAGE_PRICES.to_be_bytes(),
        TON_CONFIG_KEY_BITS,
    )
    .ok_or(invalid)?;
    let mut selected = None;
    let mut entries = 0_usize;
    collect_entries(&boc, prices, 0, 32, now, &mut entries, &mut selected).ok_or(invalid)?;
    selected.ok_or(invalid)
}

/// Walk the `Hashmap 32 StoragePrices` at `index` and keep in `selected` the entry with the
/// greatest key not after `now`. Every visited entry must decode exactly.
fn collect_entries(
    boc: &TonBoc,
    index: usize,
    prefix: u64,
    remaining: usize,
    now: u32,
    entries: &mut usize,
    selected: &mut Option<TonStoragePricesV1>,
) -> Option<()> {
    let index = ton_virtual_root_index(boc, index)?;
    let cell = boc.cells.get(index)?;
    (ton_cell_type(cell)? == TonCellType::Ordinary).then_some(())?;
    let mut reader = TonBitReader::new(cell)?;
    let (suffix, length) = super::minter_state::label(&mut reader, remaining)?;
    let remaining = remaining.checked_sub(length)?;
    let prefix = if length == 0 {
        prefix
    } else {
        prefix.checked_shl(u32::try_from(length).ok()?)? | suffix
    };
    if remaining == 0 {
        *entries += 1;
        if *entries > TON_MAX_STORAGE_PRICE_ENTRIES {
            return None;
        }
        let key = u32::try_from(prefix).ok()?;
        if reader.read_u64(8)? != TON_STORAGE_PRICES_TAG {
            return None;
        }
        let utime_since = u32::try_from(reader.read_u64(32)?).ok()?;
        let entry = TonStoragePricesV1 {
            block_gen_utime: now,
            utime_since,
            bit_price_ps: reader.read_u64(64)?,
            cell_price_ps: reader.read_u64(64)?,
            mc_bit_price_ps: reader.read_u64(64)?,
            mc_cell_price_ps: reader.read_u64(64)?,
        };
        if utime_since != key || !reader.exhausted() {
            return None;
        }
        if utime_since <= now && selected.is_none_or(|best| best.utime_since < utime_since) {
            *selected = Some(entry);
        }
        return Some(());
    }
    if reader.remaining_bits()? != 0 || reader.remaining_refs()? != 2 {
        return None;
    }
    let left = reader.read_ref()?;
    let right = reader.read_ref()?;
    collect_entries(
        boc,
        left,
        prefix << 1,
        remaining - 1,
        now,
        entries,
        selected,
    )?;
    collect_entries(
        boc,
        right,
        (prefix << 1) | 1,
        remaining - 1,
        now,
        entries,
        selected,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ton::{BitsV1, CellArenaV1, LeafV1, hashmap_edge, key_bits};

    /// `(utime_since, bit_price_ps, cell_price_ps)` of each entry, ascending.
    fn state_proof(
        network: SccpNetworkV1,
        entries: &[(u32, u64, u64)],
        tag: u64,
        include_param_18: bool,
    ) -> (Vec<u8>, H256) {
        let mut arena = CellArenaV1::new();
        let leaves = entries
            .iter()
            .map(|&(since, bit, cell)| {
                let mut bits = BitsV1::new();
                bits.uint(u128::from(tag), 8)
                    .uint(u128::from(since), 32)
                    .uint(u128::from(bit), 64)
                    .uint(u128::from(cell), 64)
                    .uint(1_000, 64)
                    .uint(500_000, 64);
                (
                    key_bits(&since.to_be_bytes(), 32),
                    LeafV1 {
                        bits,
                        refs: Vec::new(),
                    },
                )
            })
            .collect::<Vec<_>>();
        let prices = hashmap_edge(&mut arena, &leaves, 32, None);
        let prices = arena.cell(&prices.bits, &prices.refs);
        let other = arena.cell(BitsV1::new().uint(7, 32), &[]);
        let mut params = vec![(34_u32, other)];
        if include_param_18 {
            params.insert(0, (TON_CONFIG_STORAGE_PRICES, prices));
        }
        let params = params
            .into_iter()
            .map(|(key, value)| {
                (
                    key_bits(&key.to_be_bytes(), 32),
                    LeafV1 {
                        bits: BitsV1::new(),
                        refs: vec![value],
                    },
                )
            })
            .collect::<Vec<_>>();
        let config = hashmap_edge(&mut arena, &params, 32, None);
        let config = arena.cell(&config.bits, &config.refs);
        let auxiliary = arena.cell(BitsV1::new().uint(0, 16), &[]);
        let mut custom = BitsV1::new();
        custom.uint(0xcc26, 16).bit(false).uint(0, 256);
        custom.zero_currency();
        let custom = arena.cell(&custom, &[config, auxiliary]);
        let empty = arena.cell(&BitsV1::new(), &[]);
        let mut state = BitsV1::new();
        state
            .uint(u128::from(TON_SHARD_STATE_CONSTRUCTOR), 32)
            .int(i64::from(network.ton_global_id().unwrap()), 32)
            .shard_ident(-1)
            .uint(1, 32)
            .uint(0, 32)
            .uint(1_000, 32)
            .uint(1, 64)
            .uint(1, 32)
            .bit(false)
            .bit(true);
        let state = arena.cell(&state, &[empty, empty, empty, custom]);
        let bytes = arena.boc(state);
        let hash = ton_boc_single_root_hash_v1(&bytes).expect("state hash");
        (bytes, hash)
    }

    const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonTestnet;

    #[test]
    fn selects_the_newest_entry_in_force_at_the_block_time() {
        let entries = [(1_000, 1, 500), (2_000, 0, 135), (3_000, 9, 900)];
        let (proof, hash) = state_proof(NETWORK, &entries, TON_STORAGE_PRICES_TAG, true);
        let at = |now| storage_prices_in_state(NETWORK, &hash, &proof, now);
        let current = at(2_500).expect("prices at 2500");
        assert_eq!(
            current,
            TonStoragePricesV1 {
                block_gen_utime: 2_500,
                utime_since: 2_000,
                bit_price_ps: 0,
                cell_price_ps: 135,
                mc_bit_price_ps: 1_000,
                mc_cell_price_ps: 500_000,
            }
        );
        assert_eq!(at(2_000).unwrap().utime_since, 2_000, "inclusive bound");
        assert_eq!(at(1_999).unwrap().utime_since, 1_000);
        assert_eq!(at(u32::MAX).unwrap().utime_since, 3_000);
        assert_eq!(
            at(999),
            Err(TonNativeSourceError::InvalidBoc),
            "none in force"
        );
    }

    #[test]
    fn refuses_another_network_a_missing_parameter_and_malformed_entries() {
        let entries = [(1_000, 0, 135)];
        let (proof, hash) = state_proof(NETWORK, &entries, TON_STORAGE_PRICES_TAG, true);
        assert!(storage_prices_in_state(NETWORK, &hash, &proof, 1_000).is_ok());
        assert!(
            storage_prices_in_state(SccpNetworkV1::TonMainnet, &hash, &proof, 1_000).is_err(),
            "the state names TON testnet"
        );
        assert!(storage_prices_in_state(NETWORK, &[0; 32], &proof, 1_000).is_err());
        let (proof, hash) = state_proof(NETWORK, &entries, TON_STORAGE_PRICES_TAG, false);
        assert!(storage_prices_in_state(NETWORK, &hash, &proof, 1_000).is_err());
        let (proof, hash) = state_proof(NETWORK, &entries, 0xcd, true);
        assert!(storage_prices_in_state(NETWORK, &hash, &proof, 1_000).is_err());
    }
}
