//! Metadata answers from the certificate of an appended block whose decoded body left memory.
//!
//! Kura keeps that certificate only for the exact allocation that the append validator
//! accepted and stored. The append therefore proved what needs the body: that the stored rows
//! give the executed-result preimage and that the proposal has the signed payload hash.
//! Everything else is checked here as it is for a body in memory: the quorum against the
//! independent historical configuration, the result against its preimage, and the signed
//! availability table.
//!
//! This path only spares a decode. Without a kept certificate, or while another read is
//! unfinished, the ordinary reader answers, and it also reports every storage error.

use super::{
    committed_read::{certificate_error, certified_source, verify_table},
    *,
};

impl KuraBlockStore {
    /// The metadata of `height`, or `None` when the ordinary reader must answer.
    ///
    /// # Errors
    /// Invalid authority or a local refusal. A refusal retains nothing, because the
    /// certificate stays with Kura and the next request decodes it again.
    pub(super) fn certificate_entry(
        &self,
        height: u64,
    ) -> Result<Option<SyncEntry>, Attempt<io::Error>> {
        if height <= self.genesis_height || height > self.height() {
            return Ok(None);
        }
        // One read runs at a time, and an unfinished one keeps its turn.
        let unfinished = self
            .read
            .try_lock()
            .ok_or_else(|| busy("committed read is busy"))?;
        if unfinished.is_some() {
            return Ok(None);
        }
        let Some(certificate) =
            kura_height(height).and_then(|height| self.kura.evicted_certificate(height))
        else {
            return Ok(None);
        };
        #[cfg(test)]
        CERTIFICATE_ENTRIES.set(CERTIFICATE_ENTRIES.get() + 1);
        let (header, commit_qc, availability) =
            certificate_read::decode_parts(&certificate, &self.execution_budget)
                .map_err(certificate_error)?;
        let source = certified_source(&*self.schedule, &*self.hasher, height, &header, &commit_qc)?;
        if result_of_preimage(certificate.result_preimage()) != Some(commit_qc.result) {
            return Err(invalid("stored certificate does not bind its executed result").into());
        }
        verify_table(
            &source,
            &header,
            &availability,
            &self.execution_budget,
            &*self.hasher,
        )?;
        Ok(Some(SyncEntry {
            manifest: PayloadManifest {
                header,
                availability,
            },
            commit_qc,
        }))
    }
}

#[cfg(test)]
std::thread_local! {
    /// Answers given on this test thread without a decoded body.
    static CERTIFICATE_ENTRIES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "certificate_entry_tests.rs"]
mod tests;
