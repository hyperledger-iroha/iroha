//! The exclusive image owner erases initialized bytes before the allocation and credit leave it.

use std::ops::Range;

use super::{Memory, MemoryImage};
use crate::cache_memory::OwnedAllocation;
use iroha_crypto::zeroize_value_for_confidential_discard as erase;

/// A fixed 64-bit mask covers the full ABI image without another allocation.
const REGION_BYTES: usize = 128 * 1024;

/// Local backing is private to this module. A clear bit certifies that no
/// mutable reference to those bytes has escaped since secure initialization.
/// This lifetime record is independent of private tags and reset bitmaps.
pub(super) struct LocalImage {
    bytes: OwnedAllocation<u8>,
    exposed: u64,
}

impl LocalImage {
    pub(super) fn fresh(mut bytes: OwnedAllocation<u8>) -> Self {
        // Establish a secure zero baseline even for untouched regions.
        erase(&mut bytes[..]);
        let exposed = if bytes.len().div_ceil(REGION_BYTES) > u64::BITS as usize {
            u64::MAX
        } else {
            0
        };
        Self { bytes, exposed }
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
            // The slice check and the fresh image size bound both shifts to 0..64.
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
    /// Never use a write footprint to choose the disposal cost for private execution.
    pub(crate) fn require_full_erasure(&mut self) {
        if let MemoryImage::Local(local) = &mut self.data {
            local.exposed = u64::MAX;
        }
    }
}

impl Drop for LocalImage {
    fn drop(&mut self) {
        if self.exposed == u64::MAX {
            erase(&mut self.bytes[..]);
            return;
        }
        for (index, region) in self.bytes.chunks_mut(REGION_BYTES).enumerate() {
            if self.exposed & (1_u64 << index) != 0 {
                erase(region);
            }
        }
    }
}

impl Drop for MemoryImage {
    fn drop(&mut self) {
        // Funded execution always scrubs the entire fixed allocation, including
        // INPUT and untagged bytes. The local owner runs its own destructor.
        if let Self::Funded(image) = self {
            erase(image.as_mut_slice());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
