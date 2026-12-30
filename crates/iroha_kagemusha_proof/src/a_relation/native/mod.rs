//! Production native assembly of complete fixed operation stage relations.
//!
//! Installation owns artifact authentication and canonical G1 conversion. The
//! relation owners consume typed inputs and retain every proof obligation.
//! `staged` owns the A/W chain of every multi-stage family: one-key original import,
//! proving and exact source-bound checkpoint restoration. Bootstrap, Load and the
//! consuming operations prove a single A.
//! Every family's session can be detached into move-only retained state and
//! resumed only on the exact prover instance that prepared it.
//! TODO: qualify both complete Archive chains and final Omega before wallet
//! installation. No duplicate Archive producer is retained.

pub mod artifact;

pub mod archive;

mod cells;
mod checkpoint;
mod error;
mod identity;
mod proving;
mod staged;
mod support;

pub use cells::StageConfig;
pub use checkpoint::{CheckpointKind, CheckpointLayout, terminal::TerminalLayout};
pub use error::Error;

pub mod bootstrap;
pub mod consuming;
pub mod load;
pub mod receive;
pub mod refresh;
pub mod send;
