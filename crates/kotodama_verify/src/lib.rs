//! Proof kernel of Kotodama verification.
//!
//! An obligation is a set of assumptions and a goal in the logic of
//! `specs/kotodama_verification.md` section 5. [`prove`] searches for a [`kernel::Certificate`] and
//! accepts it only after [`kernel::check`] has checked it; otherwise it reports a counterexample
//! that [`model::Model::refutes`] has evaluated, or that it does not know.
//!
//! The trusted part is [`term`] and [`kernel`]. [`search`], the simplex procedure and [`model`] can
//! only fail to find a proof. Nothing in this crate runs on a node.
pub mod kernel;
pub mod lean;
pub mod model;
pub mod rational;
pub mod search;
mod simplex;
pub mod term;

use kernel::{Certificate, Obligation};
use model::Model;
use search::{Limits, Outcome};
use term::Arena;

/// Verdict on one obligation.
#[derive(Clone, Debug)]
pub enum Verdict {
    /// The kernel accepted this certificate.
    Proved(Certificate),
    /// Every assumption is true and the goal is false in this model.
    Refuted(Box<Model>),
    /// Neither a certificate nor a counterexample was found.
    Unknown(String),
}

/// Prove or refute one obligation.
#[must_use]
pub fn prove(arena: &mut Arena, obligation: &Obligation, limits: Limits) -> Verdict {
    match search::search(arena, obligation, limits) {
        Outcome::Proved(certificate) => match kernel::check(arena, obligation, &certificate) {
            Ok(()) => Verdict::Proved(certificate),
            Err(rejection) => {
                Verdict::Unknown(format!("kernel rejected the certificate: {rejection}"))
            }
        },
        Outcome::Candidate(model) if model.refutes(arena, obligation) => Verdict::Refuted(model),
        Outcome::Candidate(_) => Verdict::Unknown(
            "no proof found, and the candidate counterexample could not be confirmed".to_owned(),
        ),
        Outcome::Unknown(reason) => Verdict::Unknown(reason.to_owned()),
    }
}
