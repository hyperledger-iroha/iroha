//! Solana as a source chain (`specs/sccp.md` §4.13.6).
//!
//! Solana has no proof that a transaction succeeded, so Taira's committee attests its events. The
//! Solana program writes one immutable [`record`] per event. Each committee member reads the
//! finalized account from its own endpoints and signs the record's exact bytes in a
//! [`statement`]. Core accepts an [`attestation`] by `q = n − f` members of its current committee.
//!
//! Nothing here performs I/O or decides trust: the node reads accounts, Core supplies the keys.

pub mod address;
pub mod attestation;
pub mod member;
pub mod proof;
pub mod record;
pub mod request;
pub mod route;
pub mod statement;
