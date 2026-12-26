//! Check authenticated State leaves under their exact retained definitions.

use iroha_data_model::{
    isi::installed_sccp as old, runtime::definition::DefinitionId,
    smart_contract::ContractArtifactId,
};
use norito::{NoritoDeserialize, NoritoSerialize, codec, core::WireLayout};

use super::{MigrationError, table};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    runtime::migration::installed::InstalledSource,
};

pub(super) type Attempt = ExecutionAttemptError<MigrationError>;

impl InstalledSource<'_> {
    /// Check one bare compact V1 key and value against their
    /// installed definition and the proposed successor codec. This covers
    /// data triggers, manifests, proposals, settlement and SoraCloud evidence.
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
        check(namespace, key, value)
    }
}

// The entry point fixes the representation before any bytes are examined.
// The two callers share the exact same typed conversions and invariants.
pub(super) trait RowCodec: From<MigrationError> {
    fn read<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
        bytes: &[u8],
        failure: MigrationError,
    ) -> Result<T, Self>;
    fn write<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Self>;
    fn receipt_source<T: NoritoSerialize>(frame: &[u8]) -> Result<&[u8], Self>;
}

// The offline copy/mirror harness owns complete canonical frames.
impl RowCodec for MigrationError {
    fn read<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
        bytes: &[u8],
        failure: MigrationError,
    ) -> Result<T, Self> {
        norito::decode_canonical(bytes).map_err(|_| failure)
    }
    fn write<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Self> {
        norito::encode_canonical(value).map_err(|_| Self::InvalidTarget)
    }
    fn receipt_source<T: NoritoSerialize>(frame: &[u8]) -> Result<&[u8], Self> {
        Ok(frame)
    }
}

fn inspect<T>(
    failure: MigrationError,
    operation: impl FnOnce() -> Result<T, norito::Error>,
) -> Result<T, Attempt> {
    norito::core::classify_decode_attempt(operation)
        .map_err(|cause| canonical_decode_attempt_error(cause, |_| failure))
}

// A World owner supplies bare V1 leaves. Only the retained receipt embedded in
// the projected value is framed. Authenticate that frame before comparing its
// exact payload to the original leaf.
impl RowCodec for Attempt {
    fn read<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
        bytes: &[u8],
        failure: MigrationError,
    ) -> Result<T, Self> {
        inspect(failure, || {
            let value = codec::decode_bare_with_layout(bytes, WireLayout::Compact)?;
            codec::verify_exact_payload_with_layout(&value, bytes, WireLayout::Compact)?;
            Ok(value)
        })
    }
    fn write<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Self> {
        inspect(MigrationError::InvalidTarget, || {
            codec::encode_bare_with_layout(value, WireLayout::Compact)
        })
    }
    fn receipt_source<T: NoritoSerialize>(frame: &[u8]) -> Result<&[u8], Self> {
        inspect(MigrationError::InvalidTarget, || {
            norito::canonical_frame_payload::<T>(frame, WireLayout::Compact.code())
        })
    }
}

// The two-sided check is deliberate. Checking only the destination would
// admit tag 70 into the predecessor, including in a proposal or trigger.
pub(super) fn verify_pair<K, V, NewK, NewV, E: RowCodec>(
    key: &[u8],
    value: &[u8],
    bound: impl FnOnce(&K, &V) -> bool,
) -> Result<(), E>
where
    K: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    V: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    NewK: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    NewV: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
{
    if !bound(
        &E::read::<K>(key, MigrationError::InvalidSource)?,
        &E::read::<V>(value, MigrationError::InvalidSource)?,
    ) {
        return Err(MigrationError::InvalidSource.into());
    }
    E::read::<NewK>(key, MigrationError::InvalidTarget)?;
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
