//! Materialize the old transaction store without decoding retired instructions
//! as current transactions. The archive walk supplies the authenticated inventory.
//! These pages retain actual signed entrypoints, ballots and execution outputs.
//! Normal external replay prevention has two owners at a cut, prefix and tip.

use super::{
    HistoryError, RetainedHistory, RetainedReceiptV1, RetainedReplayEntryV1, identity,
    project_original,
};
use iroha_data_model::sumeragi_finality::SumeragiFinalityProof;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PAGE_TARGET: usize = 4 << 20;
const PAGE_LIMIT: usize = 32 << 20;
const MAX_PAGES: usize = 96;
const IMAGE_LIMIT: usize = 384 << 20;

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::OriginalTransactionV1")]
struct OriginalTransaction {
    receipt: RetainedReceiptV1,
    input: Vec<u8>,
    output: Vec<u8>,
}

/// Independent transaction membership owners in the new database. Ballots
/// stay in the execution archive. Failed external transactions stay indexed.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::ReplayOwnersV1")]
pub struct ReplayOwnersV1 {
    /// Exact source cut.
    pub height: u64,
    /// All external entries before the cut.
    pub blocks: BTreeMap<[u8; 32], u64>,
    /// External entries at the cut, in original inclusion order.
    pub latest_block: Vec<[u8; 32]>,
}

impl ReplayOwnersV1 {
    pub(super) fn from_inventory(source: &RetainedHistory) -> Self {
        let height = source.through();
        let blocks = source
            .external_index()
            .iter()
            .filter(|r| r.height < height)
            .map(|r| (r.entrypoint, r.height))
            .collect();
        let latest_block = source
            .positions
            .range((height, 0)..=(height, u32::MAX))
            .map(|(_, i)| &source.receipts()[*i])
            .filter(|r| !r.anonymous)
            .map(|r| r.entrypoint)
            .collect();
        Self {
            height,
            blocks,
            latest_block,
        }
    }
}

/// Bounded pages and an independently decodable replay database.
pub struct OriginalStore {
    /// Canonical encoded ReplayOwnersV1.
    pub membership: Vec<u8>,
    /// Ordered, bounded Norito transaction pages.
    pub pages: Vec<Vec<u8>>,
}

/// Feed the original proof bytes during the authenticated walk. Failure to
/// match a single position makes the builder permanently unusable.
#[derive(Default)]
pub struct OriginalBuilder {
    last: u64,
    failed: bool,
    page: Vec<OriginalTransaction>,
    bytes: usize,
    total: usize,
    count: usize,
    pages: Vec<Vec<u8>>,
}

impl OriginalBuilder {
    fn flush(&mut self) -> Result<(), HistoryError> {
        if self.page.is_empty() {
            return Ok(());
        }
        let page = norito::encode_canonical(&self.page).map_err(|_| HistoryError::Encoding)?;
        self.total = self
            .total
            .checked_add(page.len())
            .ok_or(HistoryError::Limit)?;
        if page.len() > PAGE_LIMIT || self.total > IMAGE_LIMIT || self.pages.len() >= MAX_PAGES {
            return Err(HistoryError::Limit);
        }
        self.pages.push(page);
        self.page.clear();
        self.bytes = 0;
        Ok(())
    }

    /// Add one complete proof, including heights without any user transactions.
    ///
    /// # Errors
    /// Rejects gaps, changed originals, missing receipts and oversized images.
    pub fn push(
        &mut self,
        inventory: &RetainedHistory,
        proof: &SumeragiFinalityProof,
    ) -> Result<(), HistoryError> {
        let bad = self.failed;
        self.failed = true;
        if bad
            || self.last.checked_add(1) != Some(proof.height())
            || proof.height() > inventory.through()
        {
            return Err(HistoryError::Source);
        }
        project_original(
            proof.height(),
            &proof.block_wire,
            |row, input, output| {
                if inventory.receipt(row.height, row.position) != Some(&row) {
                    return Err(HistoryError::Receipt);
                }
                let added = input
                    .len()
                    .checked_add(output.len())
                    .and_then(|n| n.checked_add(192))
                    .ok_or(HistoryError::Limit)?;
                if added > PAGE_LIMIT {
                    return Err(HistoryError::Limit);
                }
                if self.bytes + added > PAGE_TARGET {
                    self.flush()?;
                }
                self.page.push(OriginalTransaction {
                    receipt: row,
                    input: input.to_vec(),
                    output: output.to_vec(),
                });
                self.bytes += added;
                self.count += 1;
                Ok(())
            },
            |_| {},
        )?;
        self.last = proof.height();
        self.failed = false;
        Ok(())
    }

    /// Seal the retained data after the last verified block.
    ///
    /// # Errors
    /// Refuses partial walks and invalid or oversized pages.
    pub fn finish(mut self, inventory: &RetainedHistory) -> Result<OriginalStore, HistoryError> {
        if self.failed
            || self.last != inventory.through()
            || self.count != inventory.receipts().len()
        {
            return Err(HistoryError::Source);
        }
        self.flush()?;
        let membership = norito::encode_canonical(&ReplayOwnersV1::from_inventory(inventory))
            .map_err(|_| HistoryError::Encoding)?;
        Ok(OriginalStore {
            membership,
            pages: self.pages,
        })
    }
}

impl OriginalStore {
    /// Rebuild the receipt and replay inventory from the bytes actually stored.
    /// Compare every original in execution order, then compare the independently
    /// stored prefix and tip ownership. The returned image is reconstructed here.
    ///
    /// # Errors
    /// Refuses truncated or reordered pages, altered witnesses, wrong outcomes,
    /// duplicate IDs, non-canonical rows and any mismatch with the source.
    pub fn readback(&self, source: &RetainedHistory) -> Result<RetainedHistory, HistoryError> {
        let _flags = super::codec::DecodeFlagsGuard::enter(super::codec::default_encode_flags());
        let fail = HistoryError::Readback;
        if !(1..=MAX_PAGES).contains(&self.pages.len()) || self.membership.len() > super::MAX_IMAGE
        {
            return Err(HistoryError::Limit);
        }
        let owners: ReplayOwnersV1 = norito::decode_canonical_with_limits(
            &self.membership,
            norito::canonical_decode_limits(self.membership.len()),
        )
        .map_err(|_| fail)?;
        if norito::encode_canonical(&owners).map_err(|_| fail)? != self.membership
            || owners != ReplayOwnersV1::from_inventory(source)
        {
            return Err(fail);
        }
        let mut external = owners.blocks;
        for key in owners.latest_block {
            if external.insert(key, owners.height).is_some() {
                return Err(fail);
            }
        }
        let mut positions = source.positions.iter();
        let mut receipts = Vec::with_capacity(source.receipts().len());
        let mut total = 0;
        for page in &self.pages {
            if !(1..=PAGE_LIMIT).contains(&page.len()) || page.len() > IMAGE_LIMIT - total {
                return Err(HistoryError::Limit);
            }
            total += page.len();
            let rows: Vec<OriginalTransaction> = norito::decode_canonical_with_limits(
                page,
                norito::canonical_decode_limits(page.len()),
            )
            .map_err(|_| fail)?;
            if rows.is_empty() || norito::encode_canonical(&rows).map_err(|_| fail)? != *page {
                return Err(fail);
            }
            for raw in rows {
                let row = raw.receipt;
                let (_, idx) = positions.next().ok_or(fail)?;
                if source.receipts()[*idx] != row
                    || identity(&raw.input, row.height)? != (row.entrypoint, row.anonymous)
                    || <[u8; 32]>::from(Sha256::digest(&raw.input)) != row.input_sha256
                    || <[u8; 32]>::from(Sha256::digest(&raw.output)) != row.output_sha256
                {
                    return Err(fail);
                }
                receipts.push(row);
            }
        }
        if positions.next().is_some() {
            return Err(fail);
        }
        receipts.sort_by_key(|r| r.entrypoint);
        let ext = external
            .into_iter()
            .map(|(entrypoint, height)| RetainedReplayEntryV1 { entrypoint, height })
            .collect();
        RetainedHistory::from_target(owners.height, ext, receipts)
    }
}
