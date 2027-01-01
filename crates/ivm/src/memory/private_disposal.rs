//! Final exclusive image disposal precedes backing deallocation and reservation refund.

use super::MemoryImage;

/// One comparison and wipe step. The last step of an image can be shorter.
const BLOCK_BYTES: usize = 4096;
static ZERO_BLOCK: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];

impl Drop for MemoryImage {
    fn drop(&mut self) {
        // Local images are exact boxed slices. Funded images have fully
        // initialized fixed backing before becoming a MemoryImage. Scrub the
        // whole initialized image, including INPUT and bytes with no live tag.
        // Child backing and original charges are released only after this Drop.
        //
        // The wipe is one volatile store per byte and an image is megabytes of
        // which a run writes a few pages. Every block is read here; only one
        // that is already zero skips the stores, whatever the leaf tracking says.
        for block in self.chunks_mut(BLOCK_BYTES) {
            if *block != ZERO_BLOCK[..block.len()] {
                iroha_crypto::zeroize_value_for_confidential_discard(block);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
