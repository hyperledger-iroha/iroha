//! Recover an application blob from the RS16 inventory of its authenticated DA manifest.
//! A source may supply any subset of the manifest's indexed data and parity chunks.

use crate::{PlanFromManifestError, build_plan_from_da_manifest};
use iroha_data_model::da::manifest::{ChunkCommitment, ChunkRole, DaManifestV1};
use iroha_primitives::erasure::rs16::{
    compact::repair_line_into,
    product::{ProductError, ProductShape},
};
use std::io;
use thiserror::Error;

/// Recovery failed before a complete, digest-verified payload could be returned.
#[derive(Debug, Error)]
pub enum RecoveryError {
    /// The manifest did not describe the canonical producer-ordered shard inventory.
    #[error(transparent)]
    Manifest(#[from] PlanFromManifestError),
    /// An input exceeded the first-release blob or erasure resource bounds.
    #[error("DA reconstruction exceeds the supported payload or RS16 geometry limits")]
    Geometry,
    /// Reading an actual shard failed for a reason other than its absence or corruption.
    #[error("failed to read DA chunk {index}: {source}")]
    Read {
        /// Canonical manifest index.
        index: u32,
        /// Original input error.
        source: io::Error,
    },
    /// Bounded working storage could not be reserved.
    #[error("could not reserve memory for DA reconstruction")]
    Allocation,
    /// The verified shards did not determine the remaining data within the recovery work bounds.
    #[error("insufficient verified RS16 shards to recover the original DA payload")]
    InsufficientShards,
    /// The committed shards did not form a consistent RS16 codeword.
    #[error("reconstructed RS16 shard differs from its manifest commitment or canonical padding")]
    Codeword,
    /// The complete blob or its streaming PoR verification differed from the manifest.
    #[error(transparent)]
    Verification(#[from] crate::payload_verifier::PayloadVerifyError),
    /// The reconstructed payload length or original chunk root differed from the manifest.
    #[error("reconstructed payload differs from the manifest length or PoR chunk root")]
    Payload,
}

impl From<ProductError> for RecoveryError {
    fn from(reason: ProductError) -> Self {
        match reason {
            ProductError::Shape => Self::Geometry,
            ProductError::Limit | ProductError::Insufficient => Self::InsufficientShards,
            ProductError::Allocation => Self::Allocation,
            ProductError::Inconsistent => Self::Codeword,
        }
    }
}

// These bounds cover every synchronous V1 Torii blob. Line repair and the bounded product
// solve run sequentially; the final payload is assembled after their workspaces are released.
const MAX_PAYLOAD: u64 = 64 << 20;
const MAX_PARITY: u64 = 128 << 20;
const MAX_CHUNK: u32 = 2 << 20;
const MAX_SHARDS: usize = 64;
const MAX_COMMITMENTS: usize = 16 << 10;

fn filled<T: Clone>(len: usize, value: T) -> Result<Vec<T>, RecoveryError> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(len)
        .map_err(|_| RecoveryError::Allocation)?;
    result.resize(len, value);
    Ok(result)
}

struct Cell<'a> {
    // The final source stripe has implicit all-zero data rows without commitments.
    commitment: Option<&'a ChunkCommitment>,
    bytes: Option<Vec<u8>>,
}

impl Cell<'_> {
    fn present(&self) -> bool {
        self.commitment.is_none() || self.bytes.is_some()
    }

    fn fetch(
        &mut self,
        size: usize,
        read: &mut impl FnMut(&ChunkCommitment) -> io::Result<Option<Vec<u8>>>,
    ) -> Result<(), RecoveryError> {
        let Some(chunk) = self.commitment else {
            return Ok(());
        };
        let Some(mut bytes) = read(chunk).map_err(|source| RecoveryError::Read {
            index: chunk.index,
            source,
        })?
        else {
            return Ok(());
        };
        if bytes.len() == chunk.length as usize
            && blake3::hash(&bytes).as_bytes() == chunk.commitment.as_ref()
        {
            bytes
                .try_reserve_exact(size - bytes.len())
                .map_err(|_| RecoveryError::Allocation)?;
            bytes.resize(size, 0);
            self.bytes = Some(bytes);
        }
        Ok(())
    }

    fn matches(&self, padded: &[u8]) -> bool {
        let Some(chunk) = self.commitment else {
            return padded.iter().all(|byte| *byte == 0);
        };
        let (bytes, padding) = padded.split_at(chunk.length as usize);
        padding.iter().all(|byte| *byte == 0)
            && blake3::hash(bytes).as_bytes() == chunk.commitment.as_ref()
    }
}

/// Load a canonical blob by manifest index. The caller authenticates the manifest and supplies
/// length-bounded shard bodies. Missing, wrong-length and digest-invalid bodies are erasures.
/// Data is requested first. When necessary, verified global and cross-stripe parity are used
/// iteratively. A bounded joint solve may complete a stalled product code. The final payload
/// must agree with its BLAKE3 commitment and PoR chunk root.
///
/// # Errors
/// Returns a typed error on invalid geometry, source I/O, allocation refusal, inconsistent
/// commitments, insufficient recoverable rows, or a final blob digest mismatch.
pub fn recover_payload(
    manifest: &DaManifestV1,
    mut read: impl FnMut(&ChunkCommitment) -> io::Result<Option<Vec<u8>>>,
) -> Result<Vec<u8>, RecoveryError> {
    let k = usize::from(manifest.erasure_profile.data_shards);
    let m = usize::from(manifest.erasure_profile.parity_shards);
    let extra = usize::from(manifest.erasure_profile.row_parity_stripes);
    if manifest.total_size > MAX_PAYLOAD
        || manifest.chunk_size > MAX_CHUNK
        || manifest.chunk_size < 2
        || !manifest.chunk_size.is_multiple_of(2)
        || !(1..=MAX_SHARDS).contains(&k)
        || !(1..=MAX_SHARDS).contains(&m)
        || extra > MAX_SHARDS
        || manifest.chunks.len() > MAX_COMMITMENTS
    {
        return Err(RecoveryError::Geometry);
    }
    let plan = build_plan_from_da_manifest(manifest)?;
    let data_count = plan.chunks.len();
    let stripes = data_count.div_ceil(k);
    if data_count > 1024
        || (extra > 0 && stripes > MAX_SHARDS)
        || (manifest.chunks.len() - data_count) as u64 * u64::from(manifest.chunk_size) > MAX_PARITY
    {
        return Err(RecoveryError::Geometry);
    }
    let size = manifest.chunk_size as usize;
    let width = k + m;
    let height = stripes + extra;
    let mut cells: Vec<_> = (0..width * height)
        .map(|_| Cell {
            commitment: None,
            bytes: None,
        })
        .collect();
    // The producer emits each source stripe in data/parity order, followed by column-major
    // cross-stripe commitments. The RS16 matrix itself is row-major, including implicit zeros.
    let mut inventory = manifest.chunks.iter();
    for (n, stripe) in cells.chunks_exact_mut(width).take(stripes).enumerate() {
        for cell in stripe.iter_mut().take((data_count - n * k).min(k)) {
            cell.commitment = inventory.next();
        }
        for cell in &mut stripe[k..] {
            cell.commitment = inventory.next();
        }
    }
    for column in 0..width {
        for row in stripes..height {
            cells[row * width + column].commitment = inventory.next();
        }
    }
    let missing_data = |cells: &[Cell<'_>]| {
        cells.iter().any(|cell| {
            cell.commitment
                .is_some_and(|chunk| chunk.role == ChunkRole::Data)
                && !cell.present()
        })
    };
    for stripe in cells.chunks_exact_mut(width).take(stripes) {
        for cell in &mut stripe[..k] {
            cell.fetch(size, &mut read)?;
        }
    }
    if missing_data(&cells) {
        let zero = if data_count.is_multiple_of(k) {
            Vec::new()
        } else {
            filled(size, 0_u8)?
        };
        // A healthy stripe requires no gateway parity reads. An incomplete stripe
        // needs only enough verified rows to recover its k original source rows.
        for row in 0..stripes {
            let start = row * width;
            let stripe = &mut cells[start..start + width];
            let mut missing = stripe[..k].iter().filter(|cell| !cell.present()).count();
            if missing == 0 {
                continue;
            }
            for parity in &mut stripe[k..] {
                parity.fetch(size, &mut read)?;
                if parity.present() {
                    missing -= 1;
                    if missing == 0 {
                        break;
                    }
                }
            }
            if missing == 0 {
                let indexes: Vec<_> = (start..start + width).collect();
                repair_line(&mut cells, &indexes, k, size, &zero)?;
            }
        }
        if missing_data(&cells) {
            for cell in &mut cells[stripes * width..] {
                cell.fetch(size, &mut read)?;
            }
        }
        while missing_data(&cells) {
            let mut progressed = false;
            for row in 0..height {
                let indexes: Vec<_> = (row * width..(row + 1) * width).collect();
                progressed |= repair_line(&mut cells, &indexes, k, size, &zero)?;
            }
            if extra != 0 && missing_data(&cells) {
                for column in 0..width {
                    let indexes: Vec<_> = (column..cells.len()).step_by(width).collect();
                    progressed |= repair_line(&mut cells, &indexes, stripes, size, &zero)?;
                }
            }
            if !progressed {
                if extra == 0 {
                    return Err(RecoveryError::InsufficientShards);
                }
                let shape = ProductShape {
                    data_rows: stripes,
                    data_columns: k,
                    parity_rows: extra,
                    parity_columns: m,
                    shard_bytes: size,
                };
                let mut missing = 0;
                let mut observations = 0;
                for (position, cell) in cells.iter().enumerate() {
                    if position / width < stripes && position % width < k {
                        missing += usize::from(!cell.present());
                    } else {
                        observations += usize::from(cell.present());
                    }
                }
                shape.check_recovery_budget(missing, observations)?;
                // Implicit terminal padding is a known source, even without a manifest index.
                let mut received = Vec::new();
                received
                    .try_reserve_exact(cells.len())
                    .map_err(|_| RecoveryError::Allocation)?;
                received.extend(cells.iter().map(|cell| {
                    if cell.commitment.is_none() {
                        Some(zero.as_slice())
                    } else {
                        cell.bytes.as_deref()
                    }
                }));
                let restored =
                    shape.recover(&received, |position, bytes| cells[position].matches(bytes))?;
                for (position, bytes) in restored {
                    cells[position].bytes = Some(bytes);
                }
                break;
            }
        }
    }

    // No parity shard participates in final assembly or the PoR check.
    cells.retain(|cell| {
        cell.commitment
            .is_some_and(|chunk| chunk.role == ChunkRole::Data)
    });
    let mut payload = Vec::new();
    payload
        .try_reserve_exact(manifest.total_size as usize)
        .map_err(|_| RecoveryError::Allocation)?;
    for cell in cells {
        let chunk = cell.commitment.ok_or(RecoveryError::Geometry)?;
        let bytes = cell.bytes.ok_or(RecoveryError::InsufficientShards)?;
        payload.extend_from_slice(&bytes[..chunk.length as usize]);
    }
    let (chunk_root, _) = crate::payload_verifier::por_commitment(&plan, &mut payload.as_slice())?;
    if payload.len() as u64 != manifest.total_size || &chunk_root != manifest.chunk_root.as_ref() {
        return Err(RecoveryError::Payload);
    }
    Ok(payload)
}

fn repair_line(
    cells: &mut [Cell<'_>],
    indexes: &[usize],
    k: usize,
    size: usize,
    zero: &[u8],
) -> Result<bool, RecoveryError> {
    let present = indexes
        .iter()
        .filter(|&&index| cells[index].present())
        .count();
    if present < k || present == indexes.len() {
        return Ok(false);
    }
    let missing = indexes.len() - present;
    let mut destinations = Vec::new();
    destinations
        .try_reserve_exact(missing)
        .map_err(|_| RecoveryError::Allocation)?;
    let mut received = filled(indexes.len(), None)?;
    for (&index, row) in indexes.iter().zip(&mut received) {
        let cell = &cells[index];
        *row = if cell.commitment.is_none() {
            Some(zero)
        } else {
            cell.bytes.as_deref()
        };
        if row.is_none() {
            destinations.push(index);
        }
    }
    let mut restored = filled(missing, Vec::new())?;
    for bytes in &mut restored {
        *bytes = filled(size, 0)?;
    }
    // Both row and column systematic dimensions are bounded by MAX_SHARDS.
    let mut coefficients = [0; 3 * MAX_SHARDS];
    repair_line_into(
        k,
        &received,
        &mut restored,
        &mut coefficients[..3 * k],
        |position, bytes| cells[indexes[position]].matches(bytes),
    )
    .map_err(|_| RecoveryError::Codeword)?;
    // All checks completed before any repaired buffer becomes an available input.
    for (index, bytes) in destinations.into_iter().zip(restored) {
        cells[index].bytes = Some(bytes);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use iroha_data_model::da::types::ChunkDigest;
    use iroha_primitives::erasure::rs16::compact::CompactShape;

    use super::*;

    #[test]
    fn nonzero_padding_in_a_consistent_codeword_cannot_enter_a_partial_stripe() {
        // The other source is an implicit zero. Both parity commitments describe
        // this same codeword, and the two committed payload bytes are correct.
        let original = [7, 9, 1, 0, 0, 0, 0, 0];
        let shape = CompactShape::new(original.len(), 2, 2, 4).unwrap();
        let mut codeword = vec![0; shape.encoded_bytes()];
        shape
            .encode_into(
                &original,
                &mut codeword,
                &mut vec![0; shape.workspace_words()],
            )
            .unwrap();
        let commitments: Vec<_> = codeword
            .chunks_exact(4)
            .enumerate()
            .map(|(i, row)| {
                let len = if i == 0 { 2 } else { 4 };
                ChunkCommitment::new(
                    i as u32,
                    0,
                    len as u32,
                    ChunkDigest::new(*blake3::hash(&row[..len]).as_bytes()),
                    i >= 2,
                )
            })
            .collect();
        let mut cells: Vec<_> = commitments
            .iter()
            .enumerate()
            .map(|(i, commitment)| Cell {
                commitment: (i != 1).then_some(commitment),
                bytes: (i == 2).then(|| codeword[8..12].to_vec()),
            })
            .collect();
        let result = repair_line(&mut cells, &[0, 1, 2, 3], 2, 4, &[0; 4]);
        assert!(matches!(result, Err(RecoveryError::Codeword)));
        assert!(cells[0].bytes.is_none() && cells[1].bytes.is_none() && cells[3].bytes.is_none());
    }

    #[test]
    fn peeled_line_borrows_received_bodies_and_commits_all_missing_bodies_together() {
        const SIZE: usize = 6;
        const INDEXES: [usize; 5] = [0, 2, 4, 6, 8];
        // Only four bytes of the second source are committed.
        let data = [1, 3, 5, 7, 11, 13, 17, 19, 23, 29, 0, 0];
        let shape = CompactShape::new(data.len(), 2, 3, SIZE).unwrap();
        let mut codeword = vec![0; shape.encoded_bytes()];
        shape
            .encode_into(&data, &mut codeword, &mut vec![0; shape.workspace_words()])
            .unwrap();

        // Rows 0 and 3 form the basis. Row 4 is a surplus observation. A wrong
        // commitment for absent row 2 or a self-consistently changed surplus
        // body must leave *both* missing rows unpublished.
        for changed in [None, Some(2), Some(4)] {
            let mut claimed = codeword.clone();
            if let Some(row) = changed {
                claimed[row * SIZE] ^= 1;
            }
            let commitments: Vec<_> = claimed
                .chunks_exact(SIZE)
                .enumerate()
                .map(|(row, bytes)| {
                    let len = if row == 1 { 4 } else { SIZE };
                    ChunkCommitment::new(
                        row as u32,
                        (row * SIZE) as u64,
                        len as u32,
                        ChunkDigest::new(*blake3::hash(&bytes[..len]).as_bytes()),
                        row >= 2,
                    )
                })
                .collect();
            let mut cells: Vec<_> = (0..9)
                .map(|_| Cell {
                    commitment: None,
                    bytes: None,
                })
                .collect();
            for (row, &index) in INDEXES.iter().enumerate() {
                cells[index] = Cell {
                    commitment: Some(&commitments[row]),
                    bytes: matches!(row, 0 | 3 | 4)
                        .then(|| claimed[row * SIZE..(row + 1) * SIZE].to_vec()),
                };
            }
            let owners = [0, 6, 8].map(|i| cells[i].bytes.as_ref().unwrap().as_ptr());
            let result = repair_line(&mut cells, &INDEXES, 2, SIZE, &[]);
            assert_eq!(
                owners,
                [0, 6, 8].map(|i| cells[i].bytes.as_ref().unwrap().as_ptr())
            );
            if changed.is_some() {
                assert!(matches!(result, Err(RecoveryError::Codeword)));
                assert!(cells[2].bytes.is_none() && cells[4].bytes.is_none());
            } else {
                assert!(result.unwrap());
                for (&index, expected) in INDEXES.iter().zip(codeword.chunks_exact(SIZE)) {
                    assert_eq!(cells[index].bytes.as_deref(), Some(expected));
                }
            }
        }
    }
}
