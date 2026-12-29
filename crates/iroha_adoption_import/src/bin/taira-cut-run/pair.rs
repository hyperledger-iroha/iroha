//! The two certified blocks A+1 and A+2, as proof files.
//!
//! `vote` writes them the moment they are final, into RUN and into a second place beside the
//! signing records. `finish` reads them. A block is refused in all places if it carries anything
//! but one transaction that the signed choices, or choices that they replace, name for its height.
//! An earlier one is right only because these blocks have a certificate, which every user of this
//! file verifies.

use super::{Path, Result, limits::beside, proof, proof_file, raw, signed::Signed};
use crate::LIMIT;
use iroha_adoption_import::taira_cut::{AllowedTransactions, NamedTransaction, RunBlock};
use iroha_data_model::{
    block::{SignedBlock, decode_framed_signed_block},
    sumeragi_finality::{SumeragiFinalityProof, result_of_preimage},
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use std::{io::ErrorKind, path::PathBuf};

/// The second copy of each final block: a file beside the folder of the signing records, with the
/// name of that folder. The disk of RUN can fail, and the blocks of the old chain have no other
/// place yet. It is never needed as long as RUN is there.
struct Spare {
    /// The files of A+1 and of A+2.
    files: [PathBuf; 2],
}

impl Spare {
    fn read(&self, position: usize, height: u64) -> Result<Option<SumeragiFinalityProof>> {
        let path = &self.files[position];
        match path.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
            Ok(_) => proof_file(path, height).map(Some),
        }
    }

    fn write(&self, position: usize, bytes: &[u8]) -> Result<()> {
        let path = &self.files[position];
        let unusable = "the folder of the signing records has no usable place beside it";
        OwnerDirectory::open(path.parent().ok_or(unusable)?)?.write_private_atomic(
            path.file_name().ok_or(unusable)?,
            bytes,
            PublishMode::CreateNew,
        )?;
        Ok(())
    }
}

/// Proofs of A+1 and A+2 in one private folder, named by their heights.
pub(super) struct Pair {
    folder: PrivateDirectory,
    spare: Option<Spare>,
    archived: u64,
    parent: [u8; 32],
    allowed: AllowedTransactions,
}

impl Pair {
    pub(super) fn open(folder: PrivateDirectory, signed: &Signed) -> Self {
        let source = &signed.choices().source;
        Self {
            folder,
            spare: None,
            archived: source.height,
            parent: source.block,
            allowed: signed.allowed().clone(),
        }
    }

    /// Keep a second copy of each block beside this folder of signing records.
    pub(super) fn with_spare(mut self, records: &Path) -> Result<Self> {
        let [first, second] = self.heights();
        self.spare = Some(Spare {
            files: [
                beside(records, &first.to_string())?,
                beside(records, &second.to_string())?,
            ],
        });
        Ok(self)
    }

    pub(super) const fn folder(&self) -> &PrivateDirectory {
        &self.folder
    }

    /// Height of the last old block.
    pub(super) const fn archived(&self) -> u64 {
        self.archived
    }

    /// The heights of A+1 and A+2.
    pub(super) const fn heights(&self) -> [u64; 2] {
        [self.archived + 1, self.archived + 2]
    }

    /// Position 0 for A+1 and 1 for A+2.
    fn position(&self, height: u64) -> Result<usize> {
        match height.checked_sub(self.archived) {
            Some(1) => Ok(0),
            Some(2) => Ok(1),
            _ => Err(format!("the cut has no block at height {height}").into()),
        }
    }

    /// Write one certified block. The same block with another certificate changes nothing.
    ///
    /// Both places are tried, also if one of them fails. Without the second copy the seat goes on.
    pub(super) fn keep(&self, proof: &SumeragiFinalityProof) -> Result<()> {
        let height = proof.height();
        self.check(proof)?;
        let bytes = norito::encode_canonical(proof)?;
        if let Some(spare) = &self.spare {
            let copied = match self.spare_proof(height) {
                Ok(Some(found)) => {
                    same_block(&found, proof)?;
                    Ok(())
                }
                Ok(None) => self
                    .position(height)
                    .and_then(|position| spare.write(position, &bytes)),
                Err(error) => Err(error),
            };
            if let Err(error) = copied {
                diagnostic!(
                    "WARNING: the second copy of block {height} beside the signing records is \
                     missing: {error}. Copy RUN/pair to another disk"
                );
            }
        }
        if let Some(found) = self.read(height)? {
            return same_block(&found, proof);
        }
        self.folder
            .write_atomic(format!("{height}.norito"), &bytes, PublishMode::CreateNew)?;
        self.folder.sync()?;
        Ok(())
    }

    /// The second copy of one block, checked as the first one.
    fn spare_proof(&self, height: u64) -> Result<Option<SumeragiFinalityProof>> {
        let Some(spare) = &self.spare else {
            return Ok(None);
        };
        let found = spare.read(self.position(height)?, height)?;
        if let Some(found) = &found {
            self.check(found)?;
        }
        Ok(found)
    }

    /// The bytes of a block that only the second place holds. An unusable copy counts as none.
    pub(super) fn spare_wire(&self, height: u64) -> Option<Vec<u8>> {
        match self.spare_proof(height) {
            Ok(found) => found.map(|found| found.block_wire),
            Err(error) => {
                diagnostic!(
                    "WARNING: the second copy of block {height} beside the signing records is not \
                     usable: {error}"
                );
                None
            }
        }
    }

    /// Read one kept block and check it as [`Self::keep`] does.
    pub(super) fn read(&self, height: u64) -> Result<Option<SumeragiFinalityProof>> {
        self.read_file(height).map_err(|error| {
            let file = self.folder.path().join(format!("{height}.norito"));
            format!("{}: {error}", file.display()).into()
        })
    }

    fn read_file(&self, height: u64) -> Result<Option<SumeragiFinalityProof>> {
        let name = format!("{height}.norito");
        if self.folder.read_optional(&name, LIMIT)?.is_none() {
            return Ok(None);
        }
        let found = proof(self.folder.path(), height)?;
        self.check(&found)?;
        Ok(Some(found))
    }

    /// Both blocks, for `finish`. A+2 must follow this A+1, and A+1 must follow A.
    pub(super) fn both(&self) -> Result<[SumeragiFinalityProof; 2]> {
        let one = |height| -> Result<SumeragiFinalityProof> {
            self.read(height)?
                .ok_or_else(|| format!("PAIR has no {height}.norito").into())
        };
        let pair = [one(self.archived + 1)?, one(self.archived + 2)?];
        if pair[1].block_header.prev_block_hash() != Some(pair[0].block_header.hash()) {
            return Err(
                "A+2 in PAIR follows another A+1: the two files come from different runs. Take \
                 both from the RUN/pair folder of one seat"
                    .into(),
            );
        }
        Ok(pair)
    }

    fn check(&self, proof: &SumeragiFinalityProof) -> Result<()> {
        let position = self.position(proof.height())?;
        let block = decode_framed_signed_block(&proof.block_wire)
            .map_err(|_| "a block of the cut does not decode")?;
        if block.hash() != proof.block_header.hash() {
            return Err("a proof of the cut names another block than it holds".into());
        }
        if position == 0 && proof.block_header.prev_block_hash().map(raw) != Some(self.parent) {
            return Err("A+1 does not follow the last old block of the signed choices".into());
        }
        self.carried(&block).map(drop)
    }

    /// Require that this final block carries exactly one transaction, and one that the signed
    /// choices or an earlier link name for its height. Returns which one.
    pub(super) fn carried(&self, block: &SignedBlock) -> Result<NamedTransaction> {
        let height = block.header().height().get();
        self.position(height)?;
        self.allowed
            .carried_by(block)
            .map_err(|refused| format!("block {height}: {}", refused.reason()).into())
    }

    /// Whose transaction stands in the final block of this proof, in plain words. Empty if it is
    /// the present one, as in every run without a replacement.
    pub(super) fn old_transaction(&self, proof: &SumeragiFinalityProof) -> Result<Vec<String>> {
        let block = decode_framed_signed_block(&proof.block_wire)
            .map_err(|_| "a block of the cut does not decode")?;
        let carried = self.carried(&block)?;
        Ok(if carried.replaced.is_some() {
            carried.lines()
        } else {
            Vec::new()
        })
    }
}

fn same_block(found: &SumeragiFinalityProof, new: &SumeragiFinalityProof) -> Result<()> {
    if found.block_header == new.block_header {
        return Ok(());
    }
    Err(format!(
        "this seat already holds another block at height {}. Stop all four seats and compare \
         their files",
        new.height()
    )
    .into())
}

/// Height, hash and result that a proof names. The caller has verified its certificate.
pub(super) fn made(proof: &SumeragiFinalityProof) -> Result<RunBlock> {
    let block = decode_framed_signed_block(&proof.block_wire)
        .map_err(|_| "a block of the cut does not decode")?;
    let result = block
        .commit_certificate()
        .and_then(|certificate| result_of_preimage(certificate.result_preimage()))
        .ok_or("a block of the cut has no certified result")?;
    Ok(RunBlock {
        height: proof.height(),
        block: raw(block.hash()),
        result: result.0,
    })
}

/// Open the folder of an operator with the two proofs.
pub(super) fn open_folder(path: &Path) -> Result<PrivateDirectory> {
    PrivateDirectory::open(path)
        .map_err(|error| format!("cannot open PAIR as a private folder: {error}").into())
}
