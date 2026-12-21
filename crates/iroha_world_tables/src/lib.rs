//! Canonical Norito restoration and writer acquisition for ordinary model-owned World tables.
//!
//! This crate compiles current and undo readers and initializes the original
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

macro_rules! acquire_tables {
    ($($field:ident: ($key:ty, $value:ty),)*) => {
        $(
            impl AcquireTable for mv::storage::BlockAcquisitionSlot<'_, $key, $value> {
                fn initialize_table(&mut self, mode: mv::BlockMode) {
                    mv::BlockAcquisition::initialize(self, mode);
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
    };
}

include!("tables.rs");

#[cfg(test)]
mod tests;

#[cfg(test)]
mod acquisition_tests;
