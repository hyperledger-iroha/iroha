//! Two sumchecks bind hidden chain choices, index bits and carries to the
//! virtual Keccak trace. The verifier builds one local circuit and checks
//! one input and output claim at the same point over all rows.

#[cfg(feature = "prover")]
mod byte_dot;
mod circuit;
mod offset;
mod slots;
mod votes;

#[cfg(feature = "prover")]
use super::DEPTH;
use super::{LOCAL, Layout, STRIDE};
use circuit::{CHALLENGES, Circuit, MIX_LOG};
use fastpq_prover::XmssRelation;
use fastpq_xmss_kernel::{E, Transcript, VerifierError, WiringClaims};
#[cfg(feature = "prover")]
use fiat_shamir_prover::ProverState;
#[cfg(feature = "prover")]
use keccak_gkr::OutputClaim;
#[cfg(feature = "prover")]
use primitives::hash::keccak_f;
use primitives::{field::F192 as F, multilinear::eq_table_serial};
#[cfg(feature = "prover")]
use rayon::prelude::*;

#[cfg(feature = "prover")]
type State = [u64; 25];

pub(super) fn encode(x: F) -> E {
    E::new(x.c0, x.c1, x.c2)
}

pub(super) fn decode(x: E) -> F {
    F::new(x.c0, x.c1, x.c2)
}

#[cfg(feature = "prover")]
pub(super) fn prove(
    ps: &mut ProverState,
    air: &XmssRelation,
    layout: &Layout,
    x: &[State],
) -> OutputClaim {
    let depth = layout.depth;
    let circuit = Circuit::new(air, &ps.sample_vec(CHALLENGES), depth);
    let alpha = ps.sample_vec(depth);
    let mut y = x.to_vec();
    // Expand only the physically present rows here. The column fold
    // accounts for the virtual suffix at the same padding value.
    let mut padding = [0; 25];
    keccak_f(&mut padding);
    y.par_iter_mut().for_each(|state| {
        if *state == [0; 25] {
            *state = padding;
        } else {
            keccak_f(state);
        }
    });
    let point = votes::prove(ps, &circuit, &alpha, layout, x, &y);
    let mix = eq_table_serial(&ps.sample_vec(MIX_LOG));
    slots::prove(ps, &circuit, layout, point, &mix, [x, &y])
}

pub(super) fn verify(
    tr: &mut Transcript<'_>,
    air: &XmssRelation,
    layout: &Layout,
) -> Result<WiringClaims, VerifierError> {
    let depth = layout.depth;
    let sample =
        |tr: &mut Transcript<'_>, n| (0..n).map(|_| decode(tr.sample())).collect::<Vec<_>>();
    let circuit = Circuit::new(air, &sample(tr, CHALLENGES), depth);
    let alpha = sample(tr, depth);
    let (point, projections) = votes::verify(tr, &circuit, &alpha, layout.offsets[1])?;
    let mix = eq_table_serial(&sample(tr, MIX_LOG));
    slots::verify(tr, &circuit, layout, point, &projections, &mix)
}
