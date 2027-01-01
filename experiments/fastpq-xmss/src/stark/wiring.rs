//! Two sumchecks bind hidden chain choices, index bits and carries to the
//! Keccak commitment. The verifier constructs a single local circuit. Its
//! only batch-dependent loops run over log(count) coordinates.

mod byte_dot;
mod circuit;
mod offset;
mod slots;
mod votes;

use super::{LOCAL, Layout, STRIDE};
use circuit::{CHALLENGES, Circuit, MIX_LOG};
use fastpq_prover::XmssRelation;
use fastpq_xmss_kernel::{E, Transcript, VerifierError, WiringClaims};
use fiat_shamir_prover::ProverState;
use keccak_gkr::{OutputClaim, Shape};
use primitives::{field::F192 as F, hash::keccak_f, multilinear::eq_table_serial};
use rayon::prelude::*;

type State = [u64; 25];

fn encode(x: F) -> E {
    E::new(x.c0, x.c1, x.c2)
}

fn decode(x: E) -> F {
    F::new(x.c0, x.c1, x.c2)
}

pub(super) fn prove(
    ps: &mut ProverState,
    air: &XmssRelation,
    shape: Shape,
    layout: &Layout,
    x: &[State],
) -> OutputClaim {
    let depth = layout.depth;
    let circuit = Circuit::new(air, &ps.sample_vec(CHALLENGES), depth);
    let alpha = ps.sample_vec(depth);
    let mut y = x.to_vec();
    // A single repeated zero suffix fills the remaining committed domain.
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
    slots::prove(ps, shape, &circuit, layout, point, &mix, [x, &y])
}

pub(super) fn verify(
    tr: &mut Transcript<'_>,
    air: &XmssRelation,
    layout: &Layout,
    log_n: usize,
) -> Result<WiringClaims, VerifierError> {
    let depth = layout.depth;
    let sample =
        |tr: &mut Transcript<'_>, n| (0..n).map(|_| decode(tr.sample())).collect::<Vec<_>>();
    let circuit = Circuit::new(air, &sample(tr, CHALLENGES), depth);
    let alpha = sample(tr, depth);
    let (point, projections) = votes::verify(tr, &circuit, &alpha, layout.offsets[1])?;
    let mix = eq_table_serial(&sample(tr, MIX_LOG));
    slots::verify(tr, &circuit, layout, log_n, point, &projections, &mix)
}
