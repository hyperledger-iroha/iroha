//! Three source-owned canonical DKG input banks, prepared before a private attempt.
//!
//! The daemon's DKG seat attempt (`irohad::beacon_bootstrap`) prepares these phase
//! banks before any private restore or fresh claim. It prepares the raw native
//! finality journal separately and tracks the open funding of its decoded blocks
//! and index.
//! There is no owned DTO fallback: generated field walks fill existing backing,
//! and extraction follows complete framed canonical comparison only.

use super::*;
use iroha_crypto::{
    Algorithm, PreparedCryptoDecodeError, PreparedPublicKeyDecode, PreparedSignatureDecode,
};
use iroha_data_model::consensus::GlobalThresholdBeaconDkgConstantProofV1;
use norito::core::{
    CanonicalField, DecodeField, DecodeIntoError, DecodeRecordFields, Encoder, FieldDestination,
    PayloadRef, PreparedRecordDestination, SequenceDestinationError, SequenceSpan,
    SerializePayload, decode_raw_byte_sequence_into, prepare_element_sequence,
};

mod common;
mod finish;
mod inline;
mod owner;
mod rows;
mod sequence;
mod session;
mod snapshot;
pub use common::GlobalThresholdBeaconInputDestinationErrorV1;
pub use owner::{
    GlobalThresholdBeaconInputErrorV1, PreparedGlobalThresholdBeaconDkgInputsV1,
    PreparedGlobalThresholdBeaconDkgPublicationV1,
    PreparedGlobalThresholdBeaconFinalSessionInputV1,
};

#[cfg(test)]
mod tests;
