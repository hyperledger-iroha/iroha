//! Additional read-only openings on the original historical TON proofs.
//! A private child of the disposable ton_native module built by rules.py.
//! No clock, profile selection, signature decision or other verifier hook.

use super::*;

/// Values from the signed masterchain header and authenticated post-state.
/// Config 29 may be absent from the supplied evidence even when the chain
/// holds it. Only count an opened, ordinary value.
pub(crate) struct Disclosure {
    pub(crate) vertical: u32,
    pub(crate) election: [u32; 4],
    pub(crate) catchain: [u32; 4],
    pub(crate) config_29_opened: bool,
}

fn four(reader: &mut TonBitReader<'_>) -> Option<[u32; 4]> {
    let mut words = [0; 4];
    for word in &mut words {
        *word = u32::try_from(reader.read_u64(32)?).ok()?;
    }
    reader.exhausted().then_some(words)
}

pub(crate) fn inspect(header: &TonMcHeaderV1, bytes: &[u8], config: &[u8]) -> Option<Disclosure> {
    let network = SccpNetworkV1::TonTestnet;
    let memory = Memory::detached();
    let (boc, cells, root) =
        ton_open_canonical_with(bytes, &header.block_id.root_hash, &memory).ok()?;
    let block = ton_parse_block(&boc, &cells, root)?;
    let prior = block.info.previous?;
    (block.info.key_block
        && block.info.seqno == header.block_id.seqno
        && prior.seqno.checked_add(1)? == block.info.seqno
        && prior.workchain == header.block_id.workchain
        && prior.shard == header.block_id.shard
        && block.info.prev_key_block_seqno == header.prev_key_block_seqno
        && block.info.gen_utime == header.gen_utime
        && block.new_state_hash == header.new_state_hash
        && Some(block.global_id) == network.ton_global_id())
    .then_some(())?;
    let mut root_cell = TonBitReader::new(boc.cells.get(ton_virtual_root_index(&boc, root)?)?)?;
    let mut info = TonBitReader::new(
        boc.cells
            .get(ton_virtual_root_index(&boc, root_cell.read_ref()?)?)?,
    )?;
    // Same TL-B BlockInfo ordering as ton_parse_block_info.
    info.skip_bits(32 + 32 + 8 + 8 + 32)?;
    let vertical = u32::try_from(info.read_u64(32)?).ok()?;
    let (state, _, root) =
        ton_open_canonical_with(config, &header.new_state_hash?, &memory).ok()?;
    let extra = ton_mc_state_extra(network, &state, root)?;
    let mut shard = TonBitReader::new(state.cells.get(ton_virtual_root_index(&state, root)?)?)?;
    shard.skip_bits(32 + 32)?;
    ton_read_shard_ident(&mut shard)?;
    (shard.read_u64(32)? == u64::from(header.block_id.seqno)
        && shard.read_u64(32)? == u64::from(vertical)
        && shard.read_u64(32)? == u64::from(header.gen_utime))
    .then_some(())?;
    let mut custom = TonBitReader::new(state.cells.get(extra)?)?;
    (custom.read_u64(16)? == u64::from(TON_MC_STATE_EXTRA_CONSTRUCTOR)).then_some(())?;
    if custom.read_bit()? {
        custom.read_ref()?;
    }
    custom.read_h256()?;
    let dictionary = custom.read_ref()?;
    let value = |key: u32| {
        ton_hashmap_ref_value(&state, dictionary, &key.to_be_bytes(), TON_CONFIG_KEY_BITS)
    };
    let election = four(&mut TonBitReader::new(
        state.cells.get(value(TON_CONFIG_ELECTION_TIMINGS)?)?,
    )?)?;
    let mut catchain = TonBitReader::new(state.cells.get(value(TON_CONFIG_CATCHAIN)?)?)?;
    match u8::try_from(catchain.read_u64(8)?).ok()? {
        TON_CATCHAIN_CONFIG_NEW_CONSTRUCTOR => catchain.skip_bits(8)?,
        TON_CATCHAIN_CONFIG_CONSTRUCTOR => (),
        _ => return None,
    }
    Some(Disclosure {
        vertical,
        election,
        catchain: four(&mut catchain)?,
        config_29_opened: value(29).is_some(),
    })
}
