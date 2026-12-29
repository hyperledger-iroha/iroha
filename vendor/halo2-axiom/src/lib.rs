#![allow(warnings)]

//! # halo2-axiom
//! This is a fork of <https://github.com/privacy-scaling-explorations/halo2>, which is itself a fork of ZCash's "halo2_proofs" crate.
//! This fork uses the KZG polynomial commitment scheme for the proving backend.
//! Publishing this crate for better versioning in Axiom's production usage.

#![cfg_attr(docsrs, feature(doc_cfg))]
// The actual lints we want to disable.
#![allow(clippy::op_ref, clippy::many_single_char_names)]
#![deny(rustdoc::broken_intra_doc_links)]
#![deny(missing_debug_implementations)]
// #![deny(missing_docs)]
// #![deny(unsafe_code)]

pub use halo2curves;
#[cfg(feature = "proof-system")]
pub mod arithmetic;
#[cfg(feature = "proof-system")]
pub mod circuit;
#[cfg(feature = "proof-system")]
pub mod fft;
#[cfg(feature = "proof-system")]
mod multicore;
#[cfg(feature = "proof-system")]
pub mod plonk;
#[cfg(feature = "proof-system")]
pub mod poly;
#[cfg(feature = "proof-system")]
pub mod transcript;

#[cfg(feature = "proof-system")]
pub mod dev;
#[cfg(feature = "proof-system")]
mod helpers;
#[cfg(feature = "proof-system")]
pub use helpers::{SerdeCurveAffine, SerdeFormat, SerdePrimeField, release_allocator_slack};
