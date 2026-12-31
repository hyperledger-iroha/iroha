//! Verify public hearing files locally. The signed read carries commitments,
//! never the filenames, document bytes or confidential case attachments.

use std::{io::Read as _, path::Path};

use super::*;
use iroha_fs::ReaderDirectory;

const REVIEW_DOMAIN: &[u8] = b"iroha.governance.economics.materials.v1";
const MAX_ARCHIVE_BYTES: u64 = 1_048_576;

// Core reserves a slot for each missing class, including one translation.
// Only Core can check author roles and conflicts against private standing.
pub(super) fn missing_kinds(docket: &DocketV1) -> usize {
    let mut kinds = docket.materials.iter().map(|p| p.kind);
    let missing = [
        Kind::Proposal,
        Kind::Competing,
        Kind::NoAction,
        Kind::Investigation,
    ]
    .into_iter()
    .filter(|required| !kinds.clone().any(|kind| kind == *required))
    .count();
    missing + usize::from(!kinds.any(|kind| matches!(kind, Kind::Translation(_))))
}

impl Client {
    /// Compute the content ID for a public economic hearing document.
    /// Hash exactly the original file bytes, including any line endings.
    ///
    /// # Errors
    /// Refuses empty documents and files larger than 32,768 bytes.
    pub fn economic_document_digest(bytes: &[u8]) -> Result<Id> {
        eyre::ensure!(
            (1..=MAX_OPERATION_BYTES).contains(&bytes.len()),
            "invalid public economic document size"
        );
        Ok(iroha_crypto::Hash::new(bytes).into())
    }

    /// Pin the ordered public material list in a reviewed petition observation.
    /// The canonical Norito tuple commits to the V1 domain bytes, network,
    /// facility, case, record and ordered publications, including their links.
    /// Heights and availability attestations may change without republication.
    /// The separate record root commits to authors omitted from public reads.
    ///
    /// # Errors
    /// Refuses absent, inconsistent, empty or oversized publication lists.
    pub fn economic_materials_digest(view: &PetitionReadV1) -> Result<Id> {
        Self::economic_appeal_height(view)?;
        let docket = view
            .docket
            .as_ref()
            .ok_or_else(|| eyre!("missing economic petition"))?;
        eyre::ensure!(
            !docket.materials.is_empty(),
            "economic petition has no public documents"
        );
        digest(&(
            REVIEW_DOMAIN.to_vec(),
            view.network,
            view.facility,
            view.case,
            docket.status.record,
            docket.materials.clone(),
        ))
        .map_err(|_| eyre!("invalid economic publication list"))
    }

    /// Fetch the current docket by signed GET and verify every public document
    /// in a local institutional archive against the previously reviewed record
    /// and [ordered materials digest](Self::economic_materials_digest).
    /// Files are named by lowercase hexadecimal content ID, without an extension.
    /// No private evidence is requested. The archive path and bytes stay local.
    ///
    /// The returned observation distinguishes the auditor's availability
    /// attestation from this local check. Authors are private, so the caller must
    /// independently pin the record. This check cannot attest or close a hearing.
    ///
    /// # Errors
    /// Refuses a foreign or changed docket, invalid links, missing required
    /// publications, unsafe paths, changed files or digest mismatches. At most
    /// 64 files of 1 to 32,768 bytes each and 1,048,576 bytes in total may pass.
    pub fn verify_economic_materials(
        &self,
        facility: Id,
        case: Id,
        record: Id,
        reviewed: Id,
        archive: impl AsRef<Path>,
    ) -> Result<PetitionReadV1> {
        let view = self.get_economic_petition(facility, case)?;
        let docket = view
            .docket
            .as_ref()
            .ok_or_else(|| eyre!("missing economic petition"))?;
        eyre::ensure!(
            docket.status.record == record && Self::economic_materials_digest(&view)? == reviewed,
            "reviewed economic materials changed"
        );
        eyre::ensure!(
            missing_kinds(docket) == 0,
            "economic hearing lacks required public documents"
        );
        verify_archive(docket, archive.as_ref())?;
        Ok(view)
    }
}

fn verify_archive(docket: &DocketV1, path: &Path) -> Result<()> {
    let directory =
        ReaderDirectory::open(path).map_err(|_| eyre!("public economic archive unavailable"))?;
    let mut remaining = MAX_ARCHIVE_BYTES;
    let mut retained = Vec::with_capacity(docket.materials.len());
    for (index, item) in docket.materials.iter().enumerate() {
        let position = index + 1;
        let unavailable = || eyre!("public economic document {position} unavailable");
        let file = directory
            .open_retained_regular(hex::encode(item.content))
            .map_err(|_| unavailable())?;
        let length = file.file().metadata().map_err(|_| unavailable())?.len();
        eyre::ensure!(
            (1..=remaining.min(MAX_OPERATION_BYTES as u64)).contains(&length),
            "invalid public economic document or archive size at {position}"
        );
        let (actual, count) =
            iroha_crypto::Hash::new_from_reader_bounded(file.file().take(length + 1), length)
                .map_err(|_| unavailable())?;
        eyre::ensure!(
            count == length && actual.as_ref() == &item.content,
            "public economic document {position} does not match its commitment"
        );
        remaining -= count;
        retained.push(file);
    }
    // Keep all the original handles through the final namespace check.
    for file in &retained {
        file.revalidate()
            .map_err(|_| eyre!("public economic archive changed"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
