//! Declaration syntax shared by the Norito and schema derives.
//!
//! Both derives read the same `#[norito(...)]` options, tag names and enum
//! indices. Resolving them here keeps an exported schema equal to the names and
//! discriminants that the codec writes.

mod attributes;
mod enum_index;
mod rename;

pub use attributes::{ContainerAttr, FieldAttr, VariantAttr};
pub use enum_index::enum_variant_indices;
