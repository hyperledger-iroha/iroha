//! Canonical Norito restoration and writer operations for ordinary model-owned World tables.
//!
//! This crate compiles current and undo readers and operates on the original
//! writer slots for ordinary tables with model-owned types. Core selects fields,
//! enforces their order and validates the restored state against its chain.
//! Core also retains every writer during acquisition, publication and retirement.
//! Tables with a custom admission policy stay with that policy in Core.

use mv::storage::Storage;
use norito::json::{self, JsonDeserialize, JsonSerialize};

/// Decode one raw snapshot field and require its exact canonical bytes.
///
/// # Errors
/// Returns the original JSON error or rejects a noncanonical field.
pub fn decode_canonical<T: JsonDeserialize + JsonSerialize>(raw: &str) -> Result<T, json::Error> {
    let value = json::from_str::<T>(raw)?;
    // TODO: Teach Norito JSON serialization to target a comparison sink so
    // canonical verification does not need one field-sized temporary String.
    let canonical = json::to_json(&value)?;
    if canonical.as_bytes() != raw.as_bytes() {
        return Err(json::Error::Message(
            "snapshot field is not canonically encoded".to_owned(),
        ));
    }
    Ok(value)
}

/// Storage with a concrete decoder for an ordinary World table.
pub trait RestoreTable: JsonDeserialize + JsonSerialize + Sized {
    /// Restore both current values and undo entries from their canonical encoding.
    ///
    /// # Errors
    /// Returns the original JSON error or rejects a noncanonical field.
    fn decode_table(raw: &str) -> Result<Self, json::Error>;
}

macro_rules! restore_tables {
    ($($field:ident: ($key:ty, $value:ty),)*) => {
        $(
            impl RestoreTable for Storage<$key, $value> {
                fn decode_table(raw: &str) -> Result<Self, json::Error> {
                    decode_canonical(raw)
                }
            }
        )*
    };
}

/// One ordinary World table whose two writer generations are acquired together.
///
/// Initialization borrows the caller's original inert slot. Successful transfer,
/// unwinding and joint retirement remain the caller's responsibility.
pub trait AcquireTable: mv::BlockAcquisition {
    /// Acquire the original pair, retaining partial work in this slot.
    ///
    /// # Panics
    /// Exactly as for [`mv::BlockAcquisition::initialize`], including a repeated
    /// attempt on the same slot or a failed physical owner.
    fn initialize_table(&mut self, mode: mv::BlockMode);
}

/// Physical reacquisition of a suspended, still mutable table.
///
/// Only the original execution slot has this authority. It cannot be obtained
/// by releasing a frozen reader or recovering a publication attempt.
pub trait ResumeTable: mv::BlockResumption {
    /// Try to resume the exact suspended pair in its caller-owned slot.
    ///
    /// # Errors
    /// Propagates the original physical refusal, including its release wait.
    fn try_resume_table(
        &mut self,
    ) -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>>;
}

/// Publication operations on the original attached or frozen table slot.
///
/// Core still owns the enclosing field and all ordering and retirement fences.
pub trait PublishTable: mv::FrozenBlockPublication {
    /// Prepare an attached writer, retaining both generations in the slot.
    fn prepare_attached_table(&mut self);

    /// Attempt the original frozen pair without allocating a new writer.
    ///
    /// # Errors
    /// Propagates the original physical refusal, including its release wait.
    fn try_prepare_frozen_table(
        &mut self,
    ) -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>>;

    /// Recover the original immutable journal before terminal release.
    fn recover_frozen_table(&mut self) -> Self::Frozen;

    /// Install this prepared pair under the caller's joint publication fence.
    fn publish_table(&mut self);
}

macro_rules! acquire_tables {
    ($($field:ident: ($key:ty, $value:ty),)*) => {
        $(
            impl AcquireTable for mv::storage::BlockAcquisitionSlot<'_, $key, $value> {
                fn initialize_table(&mut self, mode: mv::BlockMode) {
                    mv::BlockAcquisition::initialize(self, mode);
                }
            }
            impl ResumeTable for mv::storage::BlockResumptionSlot<'_, $key, $value> {
                fn try_resume_table(
                    &mut self,
                ) -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>> {
                    mv::BlockResumption::try_resume(self)
                }
            }
            impl PublishTable for mv::storage::BlockPublicationSlot<'_, $key, $value> {
                fn prepare_attached_table(&mut self) {
                    mv::BlockPublication::prepare_publication(self);
                }
                fn try_prepare_frozen_table(
                    &mut self,
                ) -> Result<(), mv::PublicationPreparationError<core::convert::Infallible>> {
                    mv::FrozenBlockPublication::try_prepare_frozen(self)
                }
                fn recover_frozen_table(&mut self) -> Self::Frozen {
                    mv::FrozenBlockPublication::recover_frozen(self)
                }
                fn publish_table(&mut self) {
                    mv::BlockPublication::publish_prepared(self);
                }
            }
        )*
    };
}

// Emit the selection from the same declarations as the concrete operations.
// Several independently named indexes have an identical key and value type.
macro_rules! world_tables {
    ([$($persisted:ident: ($k:ty, $v:ty),)*]
     [$($derived:ident: ($dk:ty, $dv:ty),)*]
     [$($shared:ident,)*]) => {
        restore_tables! { $($persisted: ($k, $v),)* }
        acquire_tables! { $($persisted: ($k, $v),)* $($derived: ($dk, $dv),)* }

        #[cfg(test)]
        macro_rules! model_tables {
            ($apply:ident) => { $apply! { $($persisted: ($k, $v),)* } };
        }

        #[cfg(test)]
        macro_rules! derived_tables {
            ($apply:ident) => { $apply! { $($derived: ($dk, $dv),)* } };
        }

        /// Whether the named World field has a model-owned acquisition.
        ///
        /// Core additionally requires the physical slot to implement [`AcquireTable`].
        #[macro_export]
        macro_rules! is_model_table {
            $(($persisted) => { true };)*
            $(($derived) => { true };)*
            $(($shared) => { true };)*
            ($other:ident) => { false };
        }

        /// Invoke the concrete table operation or the field's own operation.
        ///
        /// Select before type checking so no ordinary operation is available
        /// for a Cell, a prepaid map or a trigger aggregate.
        #[macro_export]
        macro_rules! world_field_operation {
            $(($target:ident.$persisted, $table:ident, $local:ident) => { $target.$persisted.$table() };)*
            $(($target:ident.$derived, $table:ident, $local:ident) => { $target.$derived.$table() };)*
            $(($target:ident.$shared, $table:ident, $local:ident) => { $target.$shared.$table() };)*
            ($target:ident.$other:ident, $table:ident, $local:ident) => { $target.$other.$local() };
        }
    };
}

include!("tables.rs");

#[cfg(test)]
mod tests;

#[cfg(test)]
mod acquisition_tests;

#[cfg(test)]
mod publication_tests;
