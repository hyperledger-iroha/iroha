//! Bounded, untrusted TON destination discovery for the node keeper.
//!
//! These readers confer no TON finality or SCCP authority. Every discovered certificate
//! must pass the Core original-state forgery verifier before it can be submitted.

use super::*;
use crate::light_client::proof::SccpRotationObservationV1;
use iroha_data_model::sccp::deployment::SccpCommitteePinV1;

/// Exact transaction position used only to continue an untrusted account history scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Account transaction logical time.
    pub lt: u64,
    /// Transaction root representation hash.
    pub hash: H256,
}

/// Fixed bytes of a published `SccpCertificateEvent`, still unverified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Certificate {
    /// Original fixed QC encoding, including the signer word.
    pub qc: [u8; 116],
    /// Original X encoding.
    pub header: [u8; 221],
    /// Compressed G2 aggregate signature.
    pub aggregate_signature: [u8; 96],
}

/// Untrusted destination progress observation; never a consensus or funding fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// A reported successor and its installing checkpoint in the same transaction.
    Rotation(SccpRotationObservationV1),
    /// A reported stored checkpoint.
    Checkpoint {
        /// Checkpoint height.
        height: u64,
        /// Header identifier published by the minter at this height.
        checkpoint_id: H256,
    },
    /// A reported permanent latch.
    Latch {
        /// Generation in the latch event.
        generation: u64,
        /// Height in the latch event.
        height: u64,
    },
}

/// Untrusted final destination effect, linked to an exact successful account transaction.
/// Wallets must authenticate its source-chain proof before treating it as final settlement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// A wallet mint completed and the minter published its exact message identity.
    Finalized {
        /// Original message identity.
        message_id: H256,
        /// Original outbound nonce.
        nonce: u64,
    },
    /// The destination permanently consumed a nonce without minting.
    Voided {
        /// Bound single-message identity, or the protocol's range sentinel.
        message_id: H256,
        /// First nonce in the void range.
        first_nonce: u64,
        /// Number of permanently consumed nonces.
        count: u16,
    },
}

/// A terminal event's exact source position for the shared proof builder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalObservation {
    /// Exact minter account transaction.
    pub transaction: Cursor,
    /// External-out message index in that transaction.
    pub message_index: u16,
    /// Decoded effect, still subject to source-chain finality verification.
    pub event: TerminalEvent,
}

/// A successful burn bound to the exact incoming notification query id and sender wallet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurnObservation {
    /// Exact finalized-proof transaction position.
    pub transaction: Cursor,
    /// Outgoing transfer event index.
    pub message_index: u16,
    /// Unique retained request id propagated through the wallet burn notification.
    pub query_id: u64,
    /// Canonical Jetton wallet that sent the notification.
    pub notification_sender: H256,
    /// Computed SCCP message identity.
    pub message_id: H256,
    /// Assigned minter outbound nonce.
    pub nonce: u64,
    /// Burning basechain owner.
    pub owner: H256,
    /// Exact positive token amount.
    pub amount: u128,
    /// Hash of the canonical emitted transfer payload.
    pub payload_hash: H256,
}

/// Read the split depth and balance that augment an account entry; returns the nanotons.
fn read_balance(reader: &mut TonBitReader<'_>) -> Option<u128> {
    reader.skip_bits(5)?;
    let nanotons = ton_read_canonical_coins(reader)?;
    if reader.read_bit()? {
        reader.read_ref()?; // extra currencies
    }
    Some(nanotons)
}

fn skip_balance(reader: &mut TonBitReader<'_>) -> Option<()> {
    read_balance(reader).map(drop)
}

/// Read a discovery cursor from a liteserver's original account-state proof.
/// The proof's shard-state account key must equal the requested basechain account.
#[must_use]
pub fn account_cursor(network: SccpNetworkV1, proof: &[u8], account: &H256) -> Option<Cursor> {
    account_entry(network, proof, account).map(|(cursor, _)| cursor)
}

/// Read an account's balance (nanotons) from a liteserver's original account-state proof.
/// Like the cursor it only guides a wallet: nothing here authenticates the shard state.
#[must_use]
pub fn account_balance(network: SccpNetworkV1, proof: &[u8], account: &H256) -> Option<u128> {
    account_entry(network, proof, account).map(|(_, nanotons)| nanotons)
}

fn account_entry(network: SccpNetworkV1, proof: &[u8], account: &H256) -> Option<(Cursor, u128)> {
    let boc = parse_ton_boc_with_root_slots(proof, &Memory::detached(), &mut [0; 2])?;
    let mut found = None;
    for root in &boc.roots {
        let index = ton_virtual_root_index(&boc, *root)?;
        let mut reader = TonBitReader::new(boc.cells.get(index)?)?;
        if reader.read_u64(32)? != u64::from(TON_SHARD_STATE_CONSTRUCTOR) {
            continue;
        }
        if reader.read_i32(32)? != network.ton_global_id()? {
            return None;
        }
        let (workchain, _) = ton_read_shard_ident(&mut reader)?;
        if workchain != TON_BASECHAIN_WORKCHAIN {
            return None;
        }
        reader.skip_bits(32 + 32 + 32 + 64 + 32)?;
        reader.read_ref()?;
        reader.read_bit()?;
        let accounts = reader.read_ref()?;
        let root = ton_hashmap_aug_e_root(&boc, accounts, skip_balance)?;
        let mut leaf = ton_hashmap_aug_leaf_reader(&boc, root, account, 256, skip_balance)?;
        let nanotons = read_balance(&mut leaf)?;
        leaf.read_ref()?;
        let cursor = Cursor {
            hash: leaf.read_h256()?,
            lt: leaf.read_u64(64)?,
        };
        if !leaf.exhausted() || cursor.lt == 0 || !nonzero(&cursor.hash) || found.is_some() {
            return None;
        }
        found = Some((cursor, nanotons));
    }
    found
}

/// Refusal to accept an untrusted destination transaction page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificatePageError {
    /// The page is malformed, unlinked or exceeds the fixed root limit.
    InvalidPage,
    /// The visitor refused a discovered certificate.
    VisitorRefused,
}

impl core::fmt::Display for CertificatePageError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidPage => "invalid destination transaction page",
            Self::VisitorRefused => "destination certificate visitor refused",
        })
    }
}

impl std::error::Error for CertificatePageError {}

/// Visit certificates in at most sixteen linked account transaction roots.
///
/// Returns the next older cursor, or `None` once the account history ends. The callback
/// may refuse immediately; false or malformed data fails the complete page. No list of
/// certificates is copied. Ordinary unrelated transactions advance the discovery cursor.
///
/// # Errors
/// Returns [`CertificatePageError`] for invalid pages or callback refusal.
pub fn certificates(
    bytes: &[u8],
    account: &H256,
    cursor: Cursor,
    visit: impl FnMut(Certificate) -> bool,
    observe: impl FnMut(Progress),
) -> Result<Option<Cursor>, CertificatePageError> {
    certificates_since(bytes, account, cursor, None, visit, observe)
}

/// Follow a page of new transactions back to the keeper's previously observed tip.
///
/// With a saved tip, return `None` only when the page contains an exact link
/// to it. Continue checking the whole page even when that link is interior.
/// Without a saved tip, follow the ordinary [`certificates`] discovery rules.
///
/// # Errors
/// Refuses stale starts, missing or conflicting links, malformed pages and visitor refusal.
pub fn certificates_since(
    bytes: &[u8],
    account: &H256,
    cursor: Cursor,
    saved: Option<Cursor>,
    visit: impl FnMut(Certificate) -> bool,
    observe: impl FnMut(Progress),
) -> Result<Option<Cursor>, CertificatePageError> {
    visit_page(
        bytes,
        account,
        (cursor, saved),
        visit,
        observe,
        |_| true,
        |_| true,
    )
    .map(|page| page.next)
}

/// How far one page of an account's history reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPage {
    /// Next older transaction, or `None` at the saved position or the start of the account.
    pub next: Option<Cursor>,
    /// Block time (seconds) of the oldest transaction in the page. It is as reported by the
    /// server, but bound by hash to the cursor that the page was read from.
    pub oldest_s: u32,
}

/// Discover final mint/void effects in one bounded, hash-linked transaction page.
/// No missing event proves failure; the resulting source position requires a finalized proof.
/// With a `saved` position the page must link to it exactly, as in [`certificates_since`].
///
/// # Errors
/// Refuses malformed pages, unsuccessful event transactions and visitor refusal.
pub fn terminal_events(
    bytes: &[u8],
    account: &H256,
    cursor: Cursor,
    saved: Option<Cursor>,
    visit: impl FnMut(TerminalObservation) -> bool,
) -> Result<HistoryPage, CertificatePageError> {
    visit_page(
        bytes,
        account,
        (cursor, saved),
        |_| true,
        |_| {},
        visit,
        |_| true,
    )
}

/// Discover successful burns causally bound to their original wallet notification.
/// Every result still requires the shared finalized source proof.
/// With a `saved` position the page must link to it exactly, as in [`certificates_since`].
///
/// # Errors
/// Refuses malformed pages and callback refusals.
pub fn burns(
    bytes: &[u8],
    account: &H256,
    cursor: Cursor,
    saved: Option<Cursor>,
    visit: impl FnMut(BurnObservation) -> bool,
) -> Result<HistoryPage, CertificatePageError> {
    visit_page(
        bytes,
        account,
        (cursor, saved),
        |_| true,
        |_| {},
        |_| true,
        visit,
    )
}

fn burn_notification(
    boc: &TonBoc,
    transaction: TonParsedTransaction,
    account: &H256,
) -> Option<(u64, H256)> {
    let mut auxiliary = ordinary(boc, transaction.auxiliary_index)?;
    auxiliary.read_bit()?.then_some(())?;
    let mut message = ordinary(boc, auxiliary.read_ref()?)?;
    (!message.read_bit()?).then_some(())?; // internal message
    message.read_bit()?; // IHR disabled
    message.read_bit()?; // bounce
    (!message.read_bit()?).then_some(())?; // not a bounce
    let source = ton_read_canonical_std_address(&mut message)?.account;
    (ton_read_canonical_std_address(&mut message)?.account == *account).then_some(())?;
    ton_skip_currency_collection(&mut message)?;
    ton_skip_grams(&mut message)?;
    ton_skip_grams(&mut message)?;
    message.skip_bits(64 + 32)?;
    (!message.read_bit()?).then_some(())?; // no StateInit
    let mut body = if message.read_bit()? {
        let body = ordinary(boc, message.read_ref()?)?;
        message.exhausted().then_some(())?;
        body
    } else {
        message
    };
    (body.read_u64(32)? == 0x7bdd_97de).then_some(())?;
    Some((body.read_u64(64)?, source))
}

fn visit_page(
    bytes: &[u8],
    account: &H256,
    (cursor, saved): (Cursor, Option<Cursor>),
    mut visit: impl FnMut(Certificate) -> bool,
    mut observe: impl FnMut(Progress),
    mut terminal: impl FnMut(TerminalObservation) -> bool,
    mut burn: impl FnMut(BurnObservation) -> bool,
) -> Result<HistoryPage, CertificatePageError> {
    if saved.is_some_and(|tip| tip.lt == 0 || !nonzero(&tip.hash) || cursor.lt <= tip.lt) {
        return Err(CertificatePageError::InvalidPage);
    }
    let boc = parse_ton_boc_with_root_slots(bytes, &Memory::detached(), &mut [0; 16])
        .ok_or(CertificatePageError::InvalidPage)?;
    let hashes = ton_boc_cell_hashes(&boc).ok_or(CertificatePageError::InvalidPage)?;
    let mut expected = cursor;
    let mut joined = false;
    let mut oldest_s = None;
    for root in &boc.roots {
        let cell = boc
            .cells
            .get(*root)
            .ok_or(CertificatePageError::InvalidPage)?;
        if ton_cell_type(cell) != Some(TonCellType::Ordinary)
            || hashes
                .get(*root)
                .ok_or(CertificatePageError::InvalidPage)?
                .hashes[0]
                != expected.hash
        {
            return Err(CertificatePageError::InvalidPage);
        }
        let record = ton_account_transaction(&boc, *root, *account, expected.lt)
            .ok_or(CertificatePageError::InvalidPage)?;
        let previous = Cursor {
            hash: record.previous_hash,
            lt: record.previous_lt,
        };
        if (previous.lt != 0) != nonzero(&previous.hash) {
            return Err(CertificatePageError::InvalidPage);
        }
        // A descending chain must land on the saved hash before crossing
        // its logical time. This includes the final edge out of the page.
        if !joined
            && let Some(tip) = saved
            && previous.lt <= tip.lt
        {
            if previous != tip {
                return Err(CertificatePageError::InvalidPage);
            }
            joined = true;
        }
        oldest_s = Some(record.transaction.now);
        if let Some(transaction) = record.for_event() {
            for index in 0..transaction.out_message_count {
                let message = ton_transaction_out_message(&boc, transaction, index)
                    .ok_or(CertificatePageError::InvalidPage)?;
                if let Some(body) = ton_sccp_ext_out_body(&boc, message, account) {
                    let mut probe = body.clone();
                    let opcode = probe.read_u64(32);
                    if opcode == Some(0x5343_4346) {
                        let cert = certificate_body(&boc, body)
                            .ok_or(CertificatePageError::InvalidPage)?;
                        if !visit(cert) {
                            return Err(CertificatePageError::VisitorRefused);
                        }
                    } else if opcode == Some(u64::from(TON_SCCP_ROTATED_OP)) {
                        let Some(TonSccpEventV1::Rotation {
                            generation,
                            committee_root,
                            until_ms,
                            start_height,
                            checkpoint_id,
                            source_time_ms,
                        }) = ton_parse_sccp_rotation(&boc, transaction, index, account, probe)
                        else {
                            return Err(CertificatePageError::InvalidPage);
                        };
                        if ton_transaction_succeeded(&boc, transaction) != Some(true) {
                            return Err(CertificatePageError::InvalidPage);
                        }
                        observe(Progress::Rotation(SccpRotationObservationV1 {
                            installed: SccpCommitteePinV1 {
                                generation,
                                committee_root,
                                until_ms,
                                start_height,
                            },
                            checkpoint_id,
                            source_time_ms,
                        }));
                    } else if let Some(event) = terminal_body(body.clone()) {
                        if ton_transaction_succeeded(&boc, transaction) != Some(true) {
                            return Err(CertificatePageError::InvalidPage);
                        }
                        if !terminal(TerminalObservation {
                            transaction: expected,
                            message_index: index,
                            event,
                        }) {
                            return Err(CertificatePageError::VisitorRefused);
                        }
                    } else if let Some(TonSccpEventV1::TransferToTaira {
                        message_id,
                        nonce,
                        sender,
                        amount,
                        payload,
                    }) =
                        ton_parse_sccp_event_body_with(&boc, body.clone(), &Memory::detached())
                    {
                        if let Some((query_id, notification_sender)) =
                            burn_notification(&boc, transaction, account)
                        {
                            if ton_transaction_succeeded(&boc, transaction) != Some(true) {
                                return Err(CertificatePageError::InvalidPage);
                            }
                            if !burn(BurnObservation {
                                transaction: expected,
                                message_index: index,
                                query_id,
                                notification_sender,
                                message_id,
                                nonce,
                                owner: sender,
                                amount,
                                payload_hash: crate::v1::hashes::payload_hash(&payload),
                            }) {
                                return Err(CertificatePageError::VisitorRefused);
                            }
                        }
                    } else if let Some(progress) = progress_body(body) {
                        observe(progress);
                    }
                }
            }
        }
        expected = previous;
    }
    Ok(HistoryPage {
        next: (!joined && expected.lt != 0).then_some(expected),
        oldest_s: oldest_s.ok_or(CertificatePageError::InvalidPage)?,
    })
}

fn terminal_body(mut body: TonBitReader<'_>) -> Option<TerminalEvent> {
    let event = match body.read_u64(32)? {
        value if value == u64::from(TON_SCCP_FINALIZED_OP) => TerminalEvent::Finalized {
            message_id: body.read_h256()?,
            nonce: body.read_u64(64)?,
        },
        value if value == u64::from(TON_SCCP_VOIDED_OP) => TerminalEvent::Voided {
            message_id: body.read_h256()?,
            first_nonce: body.read_u64(64)?,
            count: u16::try_from(body.read_u64(16)?).ok()?,
        },
        _ => return None,
    };
    body.exhausted().then_some(event)
}

fn progress_body(mut body: TonBitReader<'_>) -> Option<Progress> {
    let event = match body.read_u64(32)? {
        value if value == u64::from(TON_SCCP_CHECKPOINTED_OP) => {
            let height = body.read_u64(64)?;
            let checkpoint_id = body.read_h256()?;
            Progress::Checkpoint {
                height,
                checkpoint_id,
            }
        }
        0x5343_4c54 => {
            if !(1..=3).contains(&body.read_u64(8)?) {
                return None;
            }
            let generation = body.read_u64(64)?;
            let height = body.read_u64(64)?;
            body.read_h256()?;
            body.read_h256()?;
            Progress::Latch { generation, height }
        }
        _ => return None,
    };
    body.exhausted().then_some(event)
}

fn read_array<const N: usize>(reader: &mut TonBitReader<'_>) -> Option<[u8; N]> {
    let mut out = [0; N];
    for byte in &mut out {
        *byte = u8::try_from(reader.read_u64(8)?).ok()?;
    }
    Some(out)
}

fn ordinary(boc: &TonBoc, index: usize) -> Option<TonBitReader<'_>> {
    let cell = boc.cells.get(index)?;
    (ton_cell_type(cell)? == TonCellType::Ordinary).then_some(())?;
    TonBitReader::new(cell)
}

fn certificate_body(boc: &TonBoc, mut body: TonBitReader<'_>) -> Option<Certificate> {
    if body.read_u64(32)? != 0x5343_4346 {
        return None;
    }
    let height = body.read_u64(64)?;
    let generation = body.read_u64(64)?;
    let mut cert = ordinary(boc, body.read_ref()?)?;
    body.exhausted().then_some(())?;
    let aggregate_signature = read_array(&mut cert)?;
    let signers: [u8; 4] = read_array(&mut cert)?;
    let mut qc_reader = ordinary(boc, cert.read_ref()?)?;
    let mut head = ordinary(boc, cert.read_ref()?)?;
    cert.exhausted().then_some(())?;
    let mut qc = [0; 116];
    qc[..112].copy_from_slice(&read_array::<112>(&mut qc_reader)?);
    qc[112..].copy_from_slice(&signers);
    qc_reader.exhausted().then_some(())?;
    let mut header = [0; 221];
    header[..109].copy_from_slice(&read_array::<109>(&mut head)?);
    let mut tail = ordinary(boc, head.read_ref()?)?;
    head.exhausted().then_some(())?;
    header[109..].copy_from_slice(&read_array::<112>(&mut tail)?);
    tail.exhausted().then_some(())?;
    let parsed = crate::v1::finality::SccpFinalityHeaderV1::parse(&header).ok()?;
    if parsed.height() != height || parsed.generation() != generation {
        return None;
    }
    Some(Certificate {
        qc,
        header,
        aggregate_signature,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ton::{BitsV1, CellArenaV1, LeafV1, hashmap_edge, key_bits};

    // Frame the fixture graphs as one liteserver BoC, with a root per item
    // and all cell references relative to the combined table.
    fn discovery_boc(items: &[&[u8]]) -> Vec<u8> {
        let mut roots = Vec::new();
        let mut data = Vec::new();
        let mut count = 0;
        for item in items {
            let graph = parse_ton_boc(item).unwrap();
            roots.push(u8::try_from(count + graph.roots[0]).unwrap());
            for cell in &graph.cells {
                data.extend([cell.descriptor, cell.data_descriptor]);
                data.extend_from_slice(&cell.data);
                data.extend(cell.refs.iter().map(|r| u8::try_from(count + r).unwrap()));
            }
            count += graph.cells.len();
        }
        let mut wire = TON_BOC_MAGIC.to_vec();
        wire.extend([
            1,
            2,
            u8::try_from(count).unwrap(),
            u8::try_from(roots.len()).unwrap(),
            0,
        ]);
        wire.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
        wire.extend(roots);
        wire.extend(data);
        wire
    }

    #[test]
    fn transaction_page_follows_sixteen_exact_links_to_a_cached_installation() {
        use crate::test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1};
        let account = [7; 32];
        let (wire, hash) = SyntheticTonChainV1::transaction_boc(
            &account,
            1,
            &SyntheticTonEventV1::Rotation {
                generation: 8,
                committee_root: [3; 32],
                until_ms: 50_000,
                start_height: 10,
                now: 10,
                checkpoint: Some((account, 9, [4; 32])),
            },
            true,
        );
        let mut history = vec![(Cursor { lt: 1, hash }, wire)];
        let mut arena = CellArenaV1::new();
        let auxiliary = arena.cell(BitsV1::new().bit(false).bit(false), &[]);
        let update = arena.cell(
            BitsV1::new().uint(0x72, 8).bytes(&[1; 32]).bytes(&[2; 32]),
            &[],
        );
        let description = arena.cell(&BitsV1::new(), &[]);
        // Distinct transactions need not occupy consecutive logical times.
        for lt in (3..=33_u64).step_by(2) {
            let previous = history.last().unwrap().0;
            let mut bits = BitsV1::new();
            bits.uint(7, 4)
                .bytes(&account)
                .uint(u128::from(lt), 64)
                .bytes(&previous.hash)
                .uint(u128::from(previous.lt), 64)
                .uint(10, 32)
                .uint(0, 15)
                .uint(2, 2)
                .uint(2, 2)
                .zero_currency();
            let tx = arena.cell(&bits, &[auxiliary, update, description]);
            history.push((
                Cursor {
                    lt,
                    hash: arena.hash(tx),
                },
                arena.boc(tx),
            ));
        }
        history.reverse();
        let items: Vec<_> = history.iter().map(|(_, wire)| wire.as_slice()).collect();
        let read = |items: &[&[u8]], cursor| {
            let mut seen = Vec::new();
            let next = certificates(
                &discovery_boc(items),
                &account,
                cursor,
                |_| panic!("cached installation"),
                |progress| seen.push(progress),
            );
            (next, seen)
        };
        assert_eq!(
            read(&items[..16], history[0].0),
            (Ok(Some(history[16].0)), vec![])
        );
        let (next, seen) = read(&items[1..], history[1].0);
        assert_eq!(next, Ok(None));
        assert!(
            matches!(seen.as_slice(), [Progress::Checkpoint { height: 9, .. }, Progress::Rotation(pair)] if pair.installed.generation == 8)
        );
        let invalid = (Err(CertificatePageError::InvalidPage), vec![]);
        assert_eq!(read(&items, history[0].0), invalid);
        let mut page = items[1..].to_vec();
        page.swap(2, 3);
        assert_eq!(read(&page, history[1].0), invalid);
        page.remove(3);
        assert_eq!(read(&page, history[1].0), invalid);

        let catch_up = |items: &[&[u8]], cursor, saved| {
            certificates_since(
                &discovery_boc(items),
                &account,
                cursor,
                Some(saved),
                |_| panic!("cached installation"),
                |_| {},
            )
        };
        let tip = history[0].0;
        let saved = history[16].0;
        assert_eq!(catch_up(&items[..8], tip, saved), Ok(Some(history[8].0)));
        assert_eq!(catch_up(&items[8..16], history[8].0, saved), Ok(None));
        assert_eq!(catch_up(&items[..16], tip, history[5].0), Ok(None));
        let invalid = Err(CertificatePageError::InvalidPage);
        // Even the last edge and an edge interior to the page must match
        // both fields of the saved tip. A jump over its time is a gap.
        for index in [5, 16] {
            let known = history[index].0;
            let mut conflicting = known;
            conflicting.hash[0] ^= 1;
            assert_eq!(catch_up(&items[..16], tip, conflicting), invalid);
            let skipped = Cursor {
                lt: known.lt + 1,
                ..known
            };
            assert_eq!(catch_up(&items[..16], tip, skipped), invalid);
        }
        for stale in [tip, history[1].0] {
            assert_eq!(catch_up(&items[1..], history[1].0, stale), invalid);
        }
        let mut bad_tail = items[..16].to_vec();
        bad_tail.swap(8, 9);
        assert_eq!(catch_up(&bad_tail, tip, history[5].0), invalid);

        // The effect readers join a saved position by the same rule.
        let search = |items: &[&[u8]], cursor, saved| {
            let page = discovery_boc(items);
            let terminal = terminal_events(&page, &account, cursor, saved, |_| true);
            assert_eq!(terminal, burns(&page, &account, cursor, saved, |_| true));
            terminal
        };
        let page = |next| Ok(HistoryPage { next, oldest_s: 10 });
        assert_eq!(search(&items[..8], tip, None), page(Some(history[8].0)));
        assert_eq!(
            search(&items[..8], tip, Some(saved)),
            page(Some(history[8].0))
        );
        assert_eq!(search(&items[8..16], history[8].0, Some(saved)), page(None));
        assert_eq!(search(&items[16..], saved, None), page(None));
        let conflicting = Cursor {
            hash: [9; 32],
            ..saved
        };
        for wrong in [conflicting, tip] {
            assert_eq!(
                search(&items[..16], tip, Some(wrong)),
                Err(CertificatePageError::InvalidPage)
            );
        }
        assert_eq!(
            search(&[], tip, None),
            Err(CertificatePageError::InvalidPage)
        );
    }

    #[test]
    fn burn_discovery_binds_original_notification_query_and_wallet() {
        use crate::test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1};
        let minter = [7; 32];
        let wallet = [8; 32];
        let owner = [9; 32];
        let mut sender = vec![0; 4];
        sender.extend_from_slice(&owner);
        let payload = crate::v1::payload::SccpTransferPayloadV1::inbound(
            iroha_data_model::bridge::SccpNetworkV1::TonMainnet,
            17,
            1,
            1,
            sender,
            vec![3; 34],
        )
        .unwrap()
        .encode()
        .unwrap();
        let event = SyntheticTonEventV1::Transfer {
            message_id: [6; 32],
            nonce: 17,
            sender: owner,
            amount: 1,
            payload: payload.clone(),
        };
        for succeed in [true, false] {
            let (bytes, hash) = SyntheticTonChainV1::burn_transaction_boc(
                &minter, &wallet, 100, 19, &event, succeed,
            );
            let cursor = Cursor { lt: 100, hash };
            let mut observed = None;
            let result = burns(&bytes, &minter, cursor, None, |burn| {
                observed = Some(burn);
                true
            });
            if succeed {
                assert!(result.is_ok());
                assert_eq!(
                    observed,
                    Some(BurnObservation {
                        transaction: cursor,
                        message_index: 0,
                        query_id: 19,
                        notification_sender: wallet,
                        message_id: [6; 32],
                        nonce: 17,
                        owner,
                        amount: 1,
                        payload_hash: crate::v1::hashes::payload_hash(&payload)
                    })
                );
                assert_eq!(
                    burns(&bytes, &minter, cursor, None, |_| false),
                    Err(CertificatePageError::VisitorRefused)
                );
            } else {
                assert_eq!(result, Err(CertificatePageError::InvalidPage));
                assert!(observed.is_none());
            }
        }
    }

    #[test]
    fn terminal_discovery_requires_exact_successful_original_transaction() {
        use crate::test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1};
        let account = [0x42; 32];
        for (wire, expected) in [
            (
                SyntheticTonEventV1::Finalized {
                    message_id: [7; 32],
                    nonce: 19,
                },
                TerminalEvent::Finalized {
                    message_id: [7; 32],
                    nonce: 19,
                },
            ),
            (
                SyntheticTonEventV1::Voided {
                    message_id: [8; 32],
                    first_nonce: 20,
                    count: 1,
                },
                TerminalEvent::Voided {
                    message_id: [8; 32],
                    first_nonce: 20,
                    count: 1,
                },
            ),
        ] {
            for succeeds in [true, false] {
                let (bytes, hash) =
                    SyntheticTonChainV1::transaction_boc(&account, 100, &wire, succeeds);
                let cursor = Cursor { lt: 100, hash };
                let mut events = Vec::new();
                let result = terminal_events(&bytes, &account, cursor, None, |event| {
                    events.push(event);
                    true
                });
                if succeeds {
                    assert!(result.is_ok());
                    assert_eq!(
                        events,
                        vec![TerminalObservation {
                            transaction: cursor,
                            message_index: 0,
                            event: expected
                        }]
                    );
                    assert_eq!(
                        terminal_events(&bytes, &account, cursor, None, |_| false),
                        Err(CertificatePageError::VisitorRefused)
                    );
                    assert!(terminal_events(&bytes, &[9; 32], cursor, None, |_| true).is_err());
                    assert!(
                        terminal_events(
                            &bytes,
                            &account,
                            Cursor {
                                hash: [0; 32],
                                ..cursor
                            },
                            None,
                            |_| true
                        )
                        .is_err()
                    );
                } else {
                    assert_eq!(result, Err(CertificatePageError::InvalidPage));
                    assert!(
                        events.is_empty(),
                        "a failed mint is never a finalized effect"
                    );
                }
            }
            let bytes = SyntheticTonChainV1::event_body_boc(&wire);
            let boc = parse_ton_boc(&bytes).unwrap();
            assert_eq!(
                terminal_body(ordinary(&boc, boc.roots[0]).unwrap()),
                Some(expected)
            );
        }
    }

    #[test]
    fn published_ton_certificate_preserves_exact_wire_and_rejects_identity_changes() {
        let fixture: norito::json::Value =
            norito::json::from_str(include_str!("../../../../fixtures/sccp/finality_v1.json"))
                .unwrap();
        let fixture = &fixture["certificates"][0];
        let bytes = |field: &str| {
            crate::test_support::ethereum::hex_bytes(fixture["evm"][field].as_str().unwrap())
        };
        let x = bytes("header");
        let qc = bytes("qc");
        let signature = crate::test_support::ethereum::hex_bytes(
            fixture["aggregate_signature"]["compressed"]
                .as_str()
                .unwrap(),
        );
        let parsed = crate::v1::finality::SccpFinalityHeaderV1::parse(&x).unwrap();
        let mut arena = CellArenaV1::new();
        let tail = arena.cell(BitsV1::new().bytes(&x[109..]), &[]);
        let head = arena.cell(BitsV1::new().bytes(&x[..109]), &[tail]);
        let qc_cell = arena.cell(BitsV1::new().bytes(&qc[..112]), &[]);
        let cert = arena.cell(
            BitsV1::new().bytes(&signature).bytes(&qc[112..]),
            &[qc_cell, head],
        );
        let event = arena.cell(
            BitsV1::new()
                .uint(0x5343_4346, 32)
                .uint(parsed.height().into(), 64)
                .uint(parsed.generation().into(), 64),
            &[cert],
        );
        let boc = parse_ton_boc(&arena.boc(event)).unwrap();
        let decoded = certificate_body(&boc, ordinary(&boc, boc.roots[0]).unwrap()).unwrap();
        assert_eq!(decoded.header.as_slice(), x);
        assert_eq!(decoded.qc.as_slice(), qc);
        assert_eq!(decoded.aggregate_signature.as_slice(), signature);
        let account = [0x71; 32];
        let message = arena.cell(
            BitsV1::new()
                .uint(0b11, 2)
                .std_address(0, &account)
                .uint(0, 2)
                .uint(100, 64)
                .uint(1, 32)
                .bit(false)
                .bit(true),
            &[event],
        );
        let messages = hashmap_edge(
            &mut arena,
            &[(
                key_bits(&0_u16.to_be_bytes(), 15),
                LeafV1 {
                    bits: BitsV1::new(),
                    refs: vec![message],
                },
            )],
            15,
            None,
        );
        let messages = arena.cell(&messages.bits, &messages.refs);
        let auxiliary = arena.cell(BitsV1::new().bit(false).bit(true), &[messages]);
        let update = arena.cell(
            BitsV1::new().uint(0x72, 8).bytes(&[1; 32]).bytes(&[2; 32]),
            &[],
        );
        let description = arena.cell(&BitsV1::new(), &[]);
        let tx = arena.cell(
            BitsV1::new()
                .uint(7, 4)
                .bytes(&account)
                .uint(100, 64)
                .bytes(&[0; 32])
                .uint(0, 64)
                .uint(1, 32)
                .uint(1, 15)
                .uint(2, 2)
                .uint(2, 2)
                .zero_currency(),
            &[auxiliary, update, description],
        );
        let cursor = Cursor {
            lt: 100,
            hash: arena.hash(tx),
        };
        let transaction = arena.boc(tx);
        let mut visited = 0;
        assert_eq!(
            certificates(
                &transaction,
                &account,
                cursor,
                |certificate| {
                    assert_eq!(certificate, decoded);
                    visited += 1;
                    true
                },
                |_| panic!("only certificate")
            ),
            Ok(None)
        );
        assert_eq!(visited, 1);
        assert_eq!(
            certificates(&transaction, &[9; 32], cursor, |_| true, |_| {}),
            Err(CertificatePageError::InvalidPage)
        );
        assert!(
            certificates(
                &transaction,
                &account,
                Cursor {
                    hash: [0; 32],
                    ..cursor
                },
                |_| true,
                |_| {}
            )
            .is_err()
        );
        assert_eq!(
            certificates(&transaction, &account, cursor, |_| false, |_| {}),
            Err(CertificatePageError::VisitorRefused)
        );
        let wrong = arena.cell(
            BitsV1::new()
                .uint(0x5343_4346, 32)
                .uint((parsed.height() + 1).into(), 64)
                .uint(parsed.generation().into(), 64),
            &[cert],
        );
        let boc = parse_ton_boc(&arena.boc(wrong)).unwrap();
        assert!(certificate_body(&boc, ordinary(&boc, boc.roots[0]).unwrap()).is_none());
    }

    #[test]
    fn rotation_discovery_requires_the_adjacent_checkpoint_and_successful_transaction() {
        use crate::test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1};
        let account = [7; 32];
        let checkpoint = Some((account, 9, [4; 32]));
        for (pair, succeeds) in [
            (checkpoint, true),
            (checkpoint, false),
            (None, true),
            (Some(([8; 32], 9, [4; 32])), true),
            (Some((account, 8, [4; 32])), true),
            (Some((account, 9, [0; 32])), true),
        ] {
            let event = SyntheticTonEventV1::Rotation {
                generation: 8,
                committee_root: [3; 32],
                until_ms: 50_000,
                start_height: 10,
                now: 10,
                checkpoint: pair,
            };
            let (wire, hash) =
                SyntheticTonChainV1::transaction_boc(&account, 100, &event, succeeds);
            let mut progress = Vec::new();
            let result = certificates(
                &wire,
                &account,
                Cursor { lt: 100, hash },
                |_| panic!("cached handoff"),
                |step| progress.push(step),
            );
            if succeeds && pair == checkpoint {
                let older = result.unwrap().expect("the synthetic previous transaction");
                assert_eq!(older.lt, 99);
                assert!(nonzero(&older.hash));
                assert_eq!(
                    progress,
                    [
                        Progress::Checkpoint {
                            height: 9,
                            checkpoint_id: [4; 32]
                        },
                        Progress::Rotation(SccpRotationObservationV1 {
                            installed: SccpCommitteePinV1 {
                                generation: 8,
                                committee_root: [3; 32],
                                start_height: 10,
                                until_ms: 50_000,
                            },
                            checkpoint_id: [4; 32],
                            source_time_ms: 10_000,
                        }),
                    ]
                );
            } else {
                assert_eq!(result, Err(CertificatePageError::InvalidPage));
                assert!(!progress.iter().any(|p| matches!(p, Progress::Rotation(_))));
            }
        }
    }

    #[test]
    fn malformed_account_history_cannot_advance_past_an_empty_transaction() {
        let mut arena = CellArenaV1::new();
        let account = [8; 32];
        let auxiliary = arena.cell(BitsV1::new().bit(false).bit(false), &[]);
        let update = arena.cell(
            BitsV1::new().uint(0x72, 8).bytes(&[1; 32]).bytes(&[2; 32]),
            &[],
        );
        let description = arena.cell(&BitsV1::new(), &[]);
        for case in 0..5 {
            let mut bits = BitsV1::new();
            bits.uint(7, 4)
                .bytes(&account)
                .uint(100, 64)
                .bytes(&[u8::from(case == 1); 32])
                .uint(if case == 4 { 99 } else { 0 }, 64)
                .uint(1, 32)
                .uint(if case == 2 { 513 } else { 0 }, 15)
                .uint(2, 2)
                .uint(2, 2)
                .zero_currency();
            let refs = [auxiliary, update, description];
            let root = arena.cell(&bits, &refs[..if case == 3 { 2 } else { 3 }]);
            let cursor = Cursor {
                lt: 100,
                hash: arena.hash(root),
            };
            let wire = arena.boc(root);
            let result = certificates(
                &wire,
                &account,
                cursor,
                |_| panic!("no outputs"),
                |_| panic!("no outputs"),
            );
            if case == 0 {
                assert_eq!(result, Ok(None));
                let boc = parse_ton_boc(&wire).unwrap();
                assert!(ton_parse_transaction(&boc, boc.roots[0], account, 100).is_none());
            } else {
                assert_eq!(result, Err(CertificatePageError::InvalidPage));
            }
        }
    }

    #[test]
    fn account_entries_select_the_exact_shard_account_and_progress_has_exact_shape() {
        let mut arena = CellArenaV1::new();
        let account = [7; 32];
        let hash = [8; 32];
        let mut shard = |hash: [u8; 32]| {
            let empty = arena.cell(&BitsV1::new(), &[]);
            let mut data = BitsV1::new();
            // Split depth, then a balance of 0x012c = 300 nanotons in two bytes.
            data.uint(0, 5).uint(2, 4).uint(300, 16).bit(false);
            data.bytes(&hash).uint(123, 64);
            let leaf = LeafV1 {
                bits: data,
                refs: vec![empty],
            };
            let edge = hashmap_edge(&mut arena, &[(key_bits(&account, 256), leaf)], 256, None);
            let edge = arena.cell(&edge.bits, &edge.refs);
            let accounts = arena.cell(BitsV1::new().bit(true).uint(0, 5).zero_currency(), &[edge]);
            let mut bits = BitsV1::new();
            bits.uint(u128::from(TON_SHARD_STATE_CONSTRUCTOR), 32)
                .int(-239, 32)
                .shard_ident(0)
                .uint(0, 32)
                .uint(0, 32)
                .uint(0, 32)
                .uint(0, 64)
                .uint(0, 32)
                .bit(false)
                .bit(false);
            let state = arena.cell(&bits, &[empty, accounts, empty]);
            arena.boc(state)
        };
        let empty_cursor = shard([0; 32]);
        assert_eq!(
            account_cursor(SccpNetworkV1::TonMainnet, &empty_cursor, &account),
            None
        );
        let proof = shard(hash);
        let other = shard([9; 32]);
        let header = arena.cell(
            BitsV1::new().uint(u128::from(TON_BLOCK_CONSTRUCTOR), 32),
            &[],
        );
        let header = arena.boc(header);
        let cursor = |items: &[&[u8]]| {
            account_cursor(SccpNetworkV1::TonMainnet, &discovery_boc(items), &account)
        };
        assert_eq!(cursor(&[&header, &proof]), Some(Cursor { lt: 123, hash }));
        assert_eq!(cursor(&[&proof, &header]), Some(Cursor { lt: 123, hash }));
        assert_eq!(cursor(&[&proof, &other]), None);
        assert_eq!(cursor(&[&header, &proof, &header]), None);
        assert_eq!(
            account_cursor(SccpNetworkV1::TonMainnet, &proof, &account),
            Some(Cursor { lt: 123, hash })
        );
        assert_eq!(
            account_cursor(SccpNetworkV1::TonMainnet, &proof, &[9; 32]),
            None
        );
        assert_eq!(
            account_balance(SccpNetworkV1::TonMainnet, &proof, &account),
            Some(300)
        );
        assert_eq!(
            account_balance(SccpNetworkV1::TonTestnet, &proof, &account),
            None
        );
        assert_eq!(
            account_cursor(
                SccpNetworkV1::TonMainnet,
                &proof[..proof.len() - 1],
                &account
            ),
            None
        );
        let rotation = arena.cell(
            BitsV1::new()
                .uint(0x5343_5252, 32)
                .uint(8, 64)
                .bytes(&[3; 32])
                .uint(99, 64)
                .uint(10, 64),
            &[],
        );
        let boc = parse_ton_boc(&arena.boc(rotation)).unwrap();
        // A rotation body alone no longer signals progress.
        assert!(progress_body(ordinary(&boc, boc.roots[0]).unwrap()).is_none());
        assert!(
            certificates(
                &proof,
                &account,
                Cursor { lt: 123, hash },
                |_| panic!("not a transaction"),
                |_| {}
            )
            .is_err()
        );
    }
}
