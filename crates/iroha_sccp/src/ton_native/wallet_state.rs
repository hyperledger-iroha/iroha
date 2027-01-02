//! Bounded wallet v5r1 account-state authentication; no getter execution or VM.

use super::*;

/// Hash of the immutable standard wallet v5r1 code (wallet-contract-v5 release).
pub const CODE_HASH: H256 = [
    0x20, 0x83, 0x4b, 0x7b, 0x72, 0xb1, 0x12, 0x14, 0x7e, 0x1b, 0x2f, 0xb4, 0x57, 0xb8, 0x4e, 0x74,
    0xd1, 0xa3, 0x0f, 0x04, 0xf7, 0x37, 0xd4, 0xf6, 0x2a, 0x66, 0x8e, 0x95, 0x52, 0xd2, 0xb7, 0x2f,
];

fn skip_balance(reader: &mut TonBitReader<'_>) -> Option<()> {
    reader.skip_bits(5)?;
    ton_skip_currency_collection(reader)
}

fn account_cells(
    bytes: &[u8],
    expected: &H256,
    account: &H256,
    memory: &Memory<'_>,
) -> Option<TonAccountCells> {
    let (boc, computed, root) = ton_open_canonical_with(bytes, expected, memory).ok()?;
    let root = ton_virtual_root_index(&boc, root)?;
    let mut reader = TonBitReader::new(boc.cells.get(root)?)?;
    if !reader.read_bit()? || ton_read_canonical_std_address(&mut reader)?.account != *account {
        return None;
    }
    ton_skip_storage_used(&mut reader)?;
    match reader.read_u64(3)? {
        0 => (),
        1 => {
            reader.read_h256()?;
        }
        _ => return None,
    }
    reader.skip_bits(32)?;
    if reader.read_bit()? {
        ton_skip_grams(&mut reader)?;
    }
    reader.skip_bits(64)?;
    ton_skip_currency_collection(&mut reader)?;
    if !reader.read_bit()? {
        return None;
    } // account_active$1
    // Standard wallet and locked minter accounts have no split depth or TickTock handlers.
    if reader.read_bit()? || reader.read_bit()? || !reader.read_bit()? {
        return None;
    }
    let code = reader.read_ref()?;
    if !reader.read_bit()? {
        return None;
    }
    let data = reader.read_ref()?;
    if reader.read_bit()? || !reader.exhausted() {
        return None;
    } // no libraries
    Some(TonAccountCells {
        boc,
        computed,
        code,
        data,
    })
}

/// Original bounded account cells under their authenticated state root.
pub struct TonAccountCells {
    /// Account bag of cells.
    pub boc: TonBoc,
    /// Validated per-level cell hashes.
    pub computed: Buffer<TonComputedCell>,
    /// Exact `StateInit` code reference.
    pub code: usize,
    /// Exact `StateInit` data reference.
    pub data: usize,
}

/// Open an active ordinary account, checking its exact root and address.
///
/// # Errors
/// Refuses malformed account state or unsupported `StateInit` modifiers.
pub fn open_account_state(
    bytes: &[u8],
    expected: &H256,
    account: &H256,
    memory: &Memory<'_>,
) -> Result<TonAccountCells, TonNativeSourceError> {
    account_cells(bytes, expected, account, memory).ok_or(TonNativeSourceError::InvalidBoc)
}

fn account_seqno(
    bytes: &[u8],
    expected: &H256,
    account: &H256,
    wallet_id: u32,
    memory: &Memory<'_>,
) -> Option<u32> {
    let TonAccountCells {
        boc,
        computed,
        code,
        data,
    } = account_cells(bytes, expected, account, memory)?;
    if ton_original_tree_hash(&computed, code)? != CODE_HASH {
        return None;
    }
    let mut data = TonBitReader::new(boc.cells.get(ton_virtual_root_index(&boc, data)?)?)?;
    data.read_bit()?; // signature_allowed does not change seqno monotonicity
    let seqno = u32::try_from(data.read_u64(32)?).ok()?;
    if data.read_u64(32)? != u64::from(wallet_id) {
        return None;
    }
    data.read_h256()?; // original account hash already binds the deployed public key
    if data.read_bit()? {
        data.read_ref()?;
    } // extensions dictionary
    data.exhausted().then_some(seqno)
}

/// Authenticate the shard state update, exact account dictionary entry and v5r1 data.
///
/// # Errors
/// Refuses malformed bounded cell proofs, mismatched roots and nonstandard wallet code.
pub fn open_wallet_state(
    network: SccpNetworkV1,
    block_id: TonBlockIdExtV1,
    header: &[u8],
    state_proof: &[u8],
    account_state: &[u8],
    account: &H256,
    wallet_id: u32,
    memory: &Memory<'_>,
) -> Result<WalletSequence, TonNativeSourceError> {
    let entry = authenticated_account(network, block_id, header, state_proof, account, memory)?;
    let seqno = account_seqno(account_state, &entry.hash, account, wallet_id, memory)
        .ok_or(TonNativeSourceError::InvalidBoc)?;
    Ok(WalletSequence {
        seqno,
        as_of_s: entry.as_of_s,
    })
}

/// A standard wallet's sequence in one finalized shard block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletSequence {
    /// Sequence number the wallet accepts next.
    pub seqno: u32,
    /// Generation time (seconds) of the shard block. No later block of the shard is older.
    pub as_of_s: u32,
}

/// One account's entry in the state of a finalized shard block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountEntry {
    /// Representation hash of the account state.
    pub hash: H256,
    /// Generation time (seconds) of the shard block.
    pub as_of_s: u32,
    /// Logical time of the account's last transaction in that state.
    pub last_lt: u64,
}

/// Authenticate the exact account entry through the shard block's state update.
///
/// # Errors
/// Refuses malformed proofs and mismatched block/state/account commitments.
pub fn authenticated_account(
    network: SccpNetworkV1,
    block_id: TonBlockIdExtV1,
    header: &[u8],
    state_proof: &[u8],
    account: &H256,
    memory: &Memory<'_>,
) -> Result<AccountEntry, TonNativeSourceError> {
    let invalid = TonNativeSourceError::InvalidBoc;
    let as_of_s = ton_open_shard_block_with(network, block_id, header, memory)?.gen_utime;
    let (header_boc, header_hashes, header_root) =
        ton_open_canonical_with(header, &block_id.root_hash, memory)?;
    let state_hash = ton_parse_block(&header_boc, &header_hashes, header_root)
        .and_then(|block| block.new_state_hash)
        .ok_or(invalid)?;
    // The liteserver's proof bag: the shard block proof and the shard-state proof.
    let boc = parse_ton_boc_with_root_slots(state_proof, memory, &mut [0; 2]).ok_or(invalid)?;
    let computed = ton_boc_cell_hashes_in_order_with(&boc, (0..boc.cells.len()).rev(), memory)
        .ok_or(invalid)?;
    let mut roots = boc
        .roots
        .iter()
        .copied()
        .filter(|root| ton_proven_root_hash(&boc, &computed, *root) == Some(state_hash));
    let root = roots.next().ok_or(invalid)?;
    if roots.next().is_some() {
        return Err(invalid);
    }
    let root = ton_virtual_root_index(&boc, root).ok_or(invalid)?;
    let mut reader = TonBitReader::new(boc.cells.get(root).ok_or(invalid)?).ok_or(invalid)?;
    if reader.read_u64(32) != Some(u64::from(TON_SHARD_STATE_CONSTRUCTOR))
        || reader.read_i32(32).ok_or(invalid)?
            != network
                .ton_global_id()
                .ok_or(TonNativeSourceError::WrongNetwork)?
        || ton_read_shard_ident(&mut reader) != Some((block_id.workchain, block_id.shard))
        || reader.read_u64(32) != Some(u64::from(block_id.seqno))
    {
        return Err(invalid);
    }
    reader.skip_bits(32 + 32 + 64 + 32).ok_or(invalid)?;
    reader.read_ref().ok_or(invalid)?;
    reader.read_bit().ok_or(invalid)?;
    let accounts = reader.read_ref().ok_or(invalid)?;
    let root = ton_hashmap_aug_e_root(&boc, accounts, skip_balance).ok_or(invalid)?;
    let mut leaf =
        ton_hashmap_aug_leaf_reader(&boc, root, account, 256, skip_balance).ok_or(invalid)?;
    skip_balance(&mut leaf).ok_or(invalid)?;
    let account_cell = leaf.read_ref().ok_or(invalid)?;
    leaf.read_h256().ok_or(invalid)?;
    let last_lt = leaf.read_u64(64).ok_or(invalid)?;
    if !leaf.exhausted() {
        return Err(invalid);
    }
    let hash = ton_original_tree_hash(&computed, account_cell).ok_or(invalid)?;
    Ok(AccountEntry {
        hash,
        as_of_s,
        last_lt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::light_client::{
        initialize_light_client_with_profiles,
        profile::SccpChainProfilesV1,
        state::SccpLcMemoryStateV1,
        ton::wallet_state::{TonAccountStateProofV1, verify_wallet_state},
    };
    use iroha_data_model::sccp::light_client::{
        SccpLcBootstrapV1, SccpLcInitExpectationV1, SccpLightClientParamsV1,
    };

    /// A real TON-testnet bootstrap and wallet account-state proof (`fixtures/sccp`).
    struct Capture {
        account: H256,
        wallet_id: u32,
        seqno: u32,
        last_transaction: (u64, H256),
        bootstrap: Vec<u8>,
        bootstrap_ms: u64,
        observed_ms: u64,
        proof: TonAccountStateProofV1,
    }

    fn parse(bytes: &[u8], max_roots: usize) -> Option<TonBoc> {
        parse_ton_boc_with_root_slots(bytes, &Memory::detached(), &mut [0; 2][..max_roots])
    }

    fn bytes(value: &norito::json::Value) -> Vec<u8> {
        let text = value.as_str().unwrap().trim_start_matches("0x");
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// Blocks before TON global version 19: an exotic state update.
    const NATIVE_BLOCKS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sccp/ton_testnet_wallet_state_v1.json"
    ));
    /// Blocks of TON global version 19: a compact state update.
    const COMPACT_BLOCKS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sccp/ton_testnet_wallet_state_compact_v1.json"
    ));

    fn capture(recording: &str) -> Capture {
        let fixture: norito::json::Value = norito::json::from_str(recording).unwrap();
        let last = &fixture["last_transaction"];
        Capture {
            account: bytes(&fixture["account"]).try_into().unwrap(),
            wallet_id: u32::try_from(fixture["wallet_id"].as_u64().unwrap()).unwrap(),
            seqno: u32::try_from(fixture["seqno"].as_u64().unwrap()).unwrap(),
            last_transaction: (
                last["lt"].as_str().unwrap().parse().unwrap(),
                bytes(&last["hash"]).try_into().unwrap(),
            ),
            bootstrap: bytes(&fixture["bootstrap"]),
            bootstrap_ms: fixture["bootstrap_ms"].as_u64().unwrap(),
            observed_ms: fixture["observed_ms"].as_u64().unwrap(),
            proof: norito::json::from_value(fixture["proof"].clone()).unwrap(),
        }
    }

    #[test]
    fn a_real_testnet_wallet_proof_verifies_under_its_light_client() {
        verify_capture(NATIVE_BLOCKS, false);
    }

    #[test]
    fn a_real_testnet_wallet_proof_of_compact_blocks_verifies_under_its_light_client() {
        verify_capture(COMPACT_BLOCKS, true);
    }

    fn verify_capture(recording: &str, compact: bool) {
        let capture = capture(recording);
        let crate::light_client::ton::TonMasterchainAnchorV1::Signed(signed) =
            &capture.proof.masterchain
        else {
            panic!("the recordings are anchored in signed blocks");
        };
        for header in [&signed.header_proof, &capture.proof.shard.header_proof] {
            let (boc, computed, root) = parse_canonical_single_root_boc(header).unwrap();
            let block = ton_parse_block(&boc, &computed, root).unwrap();
            assert_eq!(block.info.compact_state_update, compact);
            assert!(block.new_state_hash.is_some());
        }
        let network = SccpNetworkV1::TonTestnet;
        let profiles = SccpChainProfilesV1::latest();
        let mut state = SccpLcMemoryStateV1::new();
        let initial = initialize_light_client_with_profiles(
            profiles,
            &state,
            network,
            SccpLcInitExpectationV1::Absent,
            &SccpLightClientParamsV1::defaults_for(network).unwrap(),
            &SccpLcBootstrapV1 {
                network,
                bytes: capture.bootstrap.clone(),
            },
            capture.bootstrap_ms,
        )
        .expect("the captured bootstrap verifies at its clock");
        state.install(network, &initial);
        let verify = |account, wallet_id| {
            verify_wallet_state(
                profiles.ton_for(network).unwrap(),
                &state,
                &capture.proof,
                account,
                wallet_id,
                capture.observed_ms,
            )
        };
        assert_eq!(
            verify(capture.account, capture.wallet_id).map(|wallet| wallet.seqno()),
            Ok(capture.seqno)
        );
        assert!(verify(capture.account, capture.wallet_id + 1).is_err());
        assert!(verify([0xe0; 32], capture.wallet_id).is_err());
        // The watch lane reads its discovery cursor from the same liteserver bag; it names the
        // wallet's last transaction as an independent indexer reports it.
        let cursor =
            crate::ton_watch::account_cursor(network, &capture.proof.state_proof, &capture.account)
                .expect("cursor");
        assert_eq!((cursor.lt, cursor.hash), capture.last_transaction);
    }

    #[test]
    fn liteserver_bags_keep_their_roots_bounded_and_distinct() {
        let bag = capture(NATIVE_BLOCKS).proof.state_proof;
        assert!(
            parse_ton_boc(&bag).is_none(),
            "single-root callers stay strict"
        );
        assert!(parse(&bag, 1).is_none());
        assert_eq!(parse(&bag, 2).map(|boc| boc.roots.len()), Some(2));
        // Header: magic, flags and size width, offset width, cell/root/absent counts, total
        // cell bytes, then the root list.
        let size = usize::from(bag[4] & 0x07);
        let roots_at = 6 + 3 * size + usize::from(bag[5]);
        let second = roots_at + size..roots_at + 2 * size;
        let mut duplicate = bag.clone();
        duplicate.copy_within(roots_at..roots_at + size, second.start);
        assert!(parse(&duplicate, 2).is_none(), "repeated root");
        let mut outside = bag.clone();
        outside.copy_within(6..6 + size, second.start);
        assert!(parse(&outside, 2).is_none(), "root past the cells");
    }
}
