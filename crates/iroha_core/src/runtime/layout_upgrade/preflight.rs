//! Check authenticated State leaves under their exact retained definitions.

use iroha_data_model::{
    isi::installed_sccp as old, runtime::definition::DefinitionId,
    smart_contract::ContractArtifactId,
};
use norito::{codec::Decode, core::DecodeAttemptError};

use super::{MigrationError, classify, leaf, table};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    runtime::migration::installed::InstalledSource,
};

pub(super) type Attempt = ExecutionAttemptError<MigrationError>;

impl InstalledSource<'_> {
    /// Check one bare compact V1 key and value against their
    /// installed definition and the proposed successor codec. This covers
    /// data triggers, manifests, sponsor revisions, proposals, settlement and SoraCloud evidence.
    /// The source owner supplies authenticated leaves from the bound view,
    /// including the owned action projection for a data trigger.
    ///
    /// This checks row compatibility only. It grants no write authority,
    /// certifies no membership and cannot discharge a live obligation.
    ///
    /// # Errors
    /// Reject an unselected or unrelated table, invalid leaf or incompatible
    /// row. Live obligations return `DrainRequired`. A local decoder
    /// refusal retains its original retry carrier.
    pub fn check_retained_row(
        &self,
        storage: DefinitionId,
        key: &[u8],
        value: &[u8],
    ) -> Result<(), ExecutionAttemptError<MigrationError>> {
        let namespace = self
            .selected_storage(storage)
            .map_err(|_| MigrationError::UnknownTable)?;
        let check = table(namespace)?
            .preflight
            .ok_or(MigrationError::UnknownTable)?;
        check(self.network(), namespace, key, value)
    }
}

// Inspection retains the original retry owner. Offline copy and mirror
// report the refusal category. Both paths verify exactly the same leaves.
pub(super) trait RowError: From<MigrationError> {
    fn from_decode(cause: DecodeAttemptError, invalid: MigrationError) -> Self;

    fn read<T: Decode>(bytes: &[u8], invalid: MigrationError) -> Result<T, Self> {
        leaf(bytes).map_err(|cause| Self::from_decode(cause, invalid))
    }
}

impl RowError for MigrationError {
    fn from_decode(cause: DecodeAttemptError, invalid: MigrationError) -> Self {
        classify(cause, invalid)
    }
}

impl RowError for Attempt {
    fn from_decode(cause: DecodeAttemptError, invalid: MigrationError) -> Self {
        canonical_decode_attempt_error(cause, |_| invalid)
    }
}

// The two-sided check is deliberate. Checking only the destination would
// admit tag 70 into the predecessor, including in a proposal or trigger.
pub(super) fn verify_pair<K: Decode, V: Decode, NewV: Decode, E: RowError>(
    key: &[u8],
    value: &[u8],
    bound: impl FnOnce(&K, &V) -> bool,
) -> Result<(), E> {
    if !bound(
        &E::read::<K>(key, MigrationError::InvalidSource)?,
        &E::read::<V>(value, MigrationError::InvalidSource)?,
    ) {
        return Err(MigrationError::InvalidSource.into());
    }
    E::read::<NewV>(value, MigrationError::InvalidTarget)?;
    Ok(())
}

// Registration requires both hashes. The artifact owner still authenticates
// the bytecode, ABI descriptor and provenance in its data space.
pub(super) fn manifest_bound(key: &ContractArtifactId, value: &old::ContractManifest) -> bool {
    value.code_hash == Some(key.code_hash) && value.abi_hash.is_some()
}

#[cfg(test)]
mod tests;
