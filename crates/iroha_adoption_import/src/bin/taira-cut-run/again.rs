//! The new blocks that are final on this seat already.
//!
//! A seat that starts again executes them again before anything else, and so does a corrected
//! program after a final A+1. The certificate of each block names its result and the State after
//! it. A program that gets others is refused here, before `vote` reads the key.

use super::{
    Path, Result,
    pair::Pair,
    source::Source,
    store_copy::{blocks_after, copies},
};
use iroha_data_model::block::{SharedSignedBlock, SignedBlock, decode_framed_signed_block};
use std::{collections::BTreeMap, path::PathBuf};

/// The execution of a block that is final already. A test has no State at A.
pub(super) trait Again {
    /// Verify the certificate, execute the block, and require the result and the State root that
    /// the certificate names.
    fn execute(&mut self, block: SignedBlock) -> Result<()>;
    /// Write the proof of the block that was executed last.
    fn keep(&mut self, pair: &Pair, height: u64) -> Result<()>;
}

impl Again for Source {
    fn execute(&mut self, block: SignedBlock) -> Result<()> {
        let block = SharedSignedBlock::try_new(block, &self.budget)
            .map_err(|_| "no memory for a block in RUN")?;
        Ok(self.prepared.replay_certified(block)?)
    }

    fn keep(&mut self, pair: &Pair, height: u64) -> Result<()> {
        Self::keep(self, pair, height).map(drop)
    }
}

/// The blocks after A that earlier starts left in RUN or beside the signing records.
pub(super) struct Final {
    blocks: Vec<SignedBlock>,
    /// Copies of stopped programs.
    copies: Vec<PathBuf>,
}

impl Final {
    /// Read them. Call this before the new copy of STORE is made, so that `copies` holds only old
    /// ones.
    pub(super) fn read(run: &Path, pair: &Pair) -> Result<Self> {
        let copies = copies(run)?;
        let left = blocks_after(run, pair.archived())?;
        let blocks = final_blocks(pair, left).map_err(|error| bad_leftover(&*error, &copies))?;
        Ok(Self { blocks, copies })
    }

    pub(super) const fn count(&self) -> usize {
        self.blocks.len()
    }

    /// The private copies that killed programs left in RUN.
    pub(super) fn copies(&self) -> &[PathBuf] {
        &self.copies
    }

    /// Execute all of them on the State at A, and write their proofs. Returns how many there were.
    pub(super) fn execute(self, again: &mut impl Again, pair: &Pair) -> Result<usize> {
        let count = self.count();
        for block in self.blocks {
            let height = block.header().height().get();
            again
                .execute(block)
                .and_then(|()| again.keep(pair, height))
                .map_err(|error| bad_leftover(&*error, &self.copies))?;
        }
        Ok(count)
    }
}

/// Name the folders from which a refused block can come. Without it every new start would end at
/// the same block.
pub(super) fn bad_leftover(error: &dyn std::error::Error, copies: &[PathBuf]) -> String {
    let mut text = format!(
        "a new block that is final already is refused: {error}. Nothing was signed here. If the \
         text speaks of another result or another State, this program executes the block in \
         another way than the seats that certified it. Then no file helps, and this program must \
         not vote: the four validators need one that gives the certified result. If the text \
         names a file in RUN/pair and that file is damaged, move this one file out of RUN, never \
         delete it, and start again. The second copy beside the signing records or another seat \
         gives the block back"
    );
    if !copies.is_empty() {
        let names: Vec<String> = copies
            .iter()
            .map(|copy| copy.display().to_string())
            .collect();
        text += &format!(
            ". If the file itself is damaged and `RUN/pair` does not hold the block, it comes from \
             an old copy: {}. Move these folders out of RUN, delete none, and start again. \
             Another seat that holds the block gives it back",
            names.join(", ")
        );
    }
    text
}

/// The blocks after A, without a gap: from RUN/pair, from the store copy of a killed program, or
/// from the second copy beside the signing records.
///
/// The replay does not know the signed choices, so each block is compared with them here,
/// before anything is executed. A transaction of an earlier link passes: the replay then verifies
/// the certificate, and such a block is finished.
pub(super) fn final_blocks(
    pair: &Pair,
    mut left: BTreeMap<u64, Vec<u8>>,
) -> Result<Vec<SignedBlock>> {
    let mut blocks = Vec::with_capacity(2);
    for height in pair.heights() {
        let found = match pair.read(height)? {
            Some(proof) => Some(proof.block_wire),
            None => left.remove(&height).or_else(|| pair.spare_wire(height)),
        };
        let Some(wire) = found else {
            break;
        };
        let block =
            decode_framed_signed_block(&wire).map_err(|_| "a block in RUN does not decode")?;
        pair.carried(&block)?;
        blocks.push(block);
    }
    Ok(blocks)
}
