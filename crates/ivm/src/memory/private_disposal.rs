//! Final exclusive image disposal precedes backing deallocation and reservation refund.

use std::ops::Range;

use super::{Memory, MemoryImage};
use crate::cache_memory::OwnedAllocation;

/// One comparison and wipe step. The last step of an image can be shorter.
const BLOCK_BYTES: usize = 4096;
static ZERO_BLOCK: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];

/// One bit per 128 KiB covers a full ABI image without allocating a bitmap.
const REGION_BYTES: usize = 128 * 1024;

/// The only backing that may skip a region is a fresh local zero allocation.
/// The bytes are private to this module. A clear bit certifies that no mutable
/// reference has ever escaped for that region, independent of guest tags,
/// Merkle commits, program loads and template resets.
pub(super) struct LocalImage {
    bytes: OwnedAllocation<u8>,
    exposed: u64,
}

impl LocalImage {
    pub(super) fn try_zeroed(len: usize) -> Result<Self, std::collections::TryReserveError> {
        let bytes = OwnedAllocation::try_zeroed(len)?;
        let exposed = if len.div_ceil(REGION_BYTES) > u64::BITS as usize {
            u64::MAX
        } else {
            0
        };
        Ok(Self { bytes, exposed })
    }

    pub(super) fn copied(bytes: OwnedAllocation<u8>) -> Self {
        Self {
            bytes,
            exposed: u64::MAX,
        }
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[inline]
    pub(super) fn write_range(&mut self, range: Range<usize>) -> &mut [u8] {
        let bytes = &mut self.bytes[range.clone()];
        if self.exposed != u64::MAX && !bytes.is_empty() {
            // The slice bounds and the checked image size keep both shifts below 64.
            let first = range.start / REGION_BYTES;
            let last = (range.end - 1) / REGION_BYTES;
            self.exposed |= (u64::MAX << first) & (u64::MAX >> (63 - last));
        }
        bytes
    }

    pub(super) fn try_retain(&self) -> bool {
        self.bytes.try_retain()
    }

    pub(super) fn mark_unmeasured(&mut self) {
        self.bytes.mark_unmeasured();
    }

    pub(super) fn remeasure_fixed(&mut self) {
        // A runtime entering the shared cache keeps full disposal thereafter.
        self.exposed = u64::MAX;
        self.bytes.remeasure_fixed();
    }
}

impl Memory {
    /// Keep the full image scan for a local VM executing private writes.
    pub(crate) fn require_full_disposal_scan(&mut self) {
        if let MemoryImage::Local(local) = &mut self.data {
            local.exposed = u64::MAX;
        }
    }
}

fn erase_blocks(bytes: &mut [u8]) {
    for block in bytes.chunks_mut(BLOCK_BYTES) {
        if *block != ZERO_BLOCK[..block.len()] {
            iroha_crypto::zeroize_value_for_confidential_discard(block);
        }
    }
}

impl Drop for LocalImage {
    fn drop(&mut self) {
        if self.exposed == u64::MAX {
            erase_blocks(&mut self.bytes);
            return;
        }
        for (index, region) in self.bytes.chunks_mut(REGION_BYTES).enumerate() {
            if self.exposed & (1_u64 << index) != 0 {
                erase_blocks(region);
            }
        }
    }
}

impl Drop for MemoryImage {
    fn drop(&mut self) {
        // LocalImage disposes its own exact boxed slice. Funded images always
        // scan the entire initialized buffer, including INPUT and untagged bytes.
        // Backing deallocation and charge refunds follow the respective wipes.
        if let Self::Funded(image) = self {
            erase_blocks(image.as_mut_slice());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
