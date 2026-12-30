//! Joint commitment to the actual coefficient columns of the tensor proof.
//! The original cap order and both recursive FRI checks stay mandatory.
//! The additional native opening is mandatory in signed Send frames.
//! TODO: qualify joint hiding and recursive composition independently.

use crate::{
    field::{
        extension::{Extendable, FieldExtension},
        types::Field,
    },
    fri::{oracle::PolynomialBatch, structure::FriOpenings},
    hash::hash_types::RichField,
    iop::challenger::Challenger,
    plonk::{config::GenericConfig, tensor::Plan},
};
use anyhow::{ensure, Result};
use std::cell::Cell;
use whir_adapter::Committed;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Idle,
    Requested,
    Measuring,
    Complete,
}
thread_local! { static PHASE: Cell<Phase> = const { Cell::new(Phase::Idle) }; }

/// Execute one proof on this thread and consume its single-use opening.
pub fn with_opening<T>(op: impl FnOnce() -> Result<T>) -> Result<(T, Records)> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PHASE.set(Phase::Idle);
            READY.set(None);
        }
    }
    ensure!(PHASE.get() == Phase::Idle);
    let _reset = Reset;
    PHASE.set(Phase::Requested);
    let result = op()?;
    ensure!(PHASE.get() == Phase::Complete, "mandatory opening missing");
    Ok((
        result,
        READY
            .take()
            .ok_or_else(|| anyhow::anyhow!("no verified opening"))?,
    ))
}

pub(super) fn begin() -> bool {
    if PHASE.get() == Phase::Requested {
        PHASE.set(Phase::Measuring);
        return true;
    }
    false
}

/// One canonical WHIR opening. Its root is already part of the signed proof.
pub type Records = Vec<u8>;
thread_local! {static READY: Cell<Option<Records>> = const { Cell::new(None) };}

const ROW_BITS: usize = 15;
const COLUMNS: usize = 128;
const GROUPS: usize = 10;

/// Concatenate the local FRI coefficient table and the first two product
/// columns twisted by g^k. At z the latter give the ordinary evaluations at gz.
pub(super) fn commit<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    tables: [&PolynomialBatch<F, C, D>; 4],
) -> Result<Committed> {
    ensure!(D == 2 && F::ORDER == 0xffff_ffff_0000_0001);
    let bits = tables[0].degree_log;
    ensure!((1..=ROW_BITS).contains(&bits));
    let width = tables.iter().map(|b| b.polynomials.len()).sum::<usize>() + 2;
    ensure!(
        (bits != ROW_BITS || width == COLUMNS) && tables[2].polynomials.len() >= 2,
        "joint table geometry"
    );
    let rows = 1usize << bits;
    // Both wallet roles occupy the exact 128 x 32768 rectangle. Some
    // arithmetic conformance tests have more columns and many fewer
    // rows. Pad their entire input to a supported power of two.
    let cells = rows
        .checked_mul(width)
        .ok_or_else(|| anyhow::anyhow!("coefficient count"))?;
    ensure!(cells <= 1 << (ROW_BITS + 7), "joint commitment capacity");
    let size = cells.next_power_of_two().max(1 << 19);
    let mut coeffs = Vec::with_capacity(size);
    for batch in tables {
        ensure!(batch.degree_log == bits);
        for p in &batch.polynomials {
            ensure!(p.coeffs.len() == rows);
            coeffs.extend(p.coeffs.iter().map(|c| c.to_canonical_u64()));
        }
    }
    let g = F::primitive_root_of_unity(bits);
    for p in &tables[2].polynomials[..2] {
        coeffs.extend(
            p.coeffs
                .iter()
                .zip(g.powers())
                .map(|(&c, t)| (c * t).to_canonical_u64()),
        );
    }
    coeffs.resize(size, 0);
    whir_adapter::commit(coeffs)
}

type Words = [u64; 2];

/// Reconstructed terminal statement. No private table is supplied by the receiver.
#[derive(Debug)]
pub struct Requests {
    root: [u64; 8],
    point: Vec<Words>,
    value: Words,
}

// Fold products W(X) Y(X) in little-endian column order. The verifier
// knows both factors from the PLONK opening prefix and the ten functionals.
// Thus neither the round polynomial nor the terminal answer goes on the wire
// as a separate sumcheck message.
fn reduce<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    fs: &mut Challenger<F, C::Hasher>,
    mut w: Vec<F::Extension>,
    mut y: Vec<F::Extension>,
    mut sum: F::Extension,
) -> Result<(Vec<F::Extension>, F::Extension)> {
    ensure!(w.len() == COLUMNS && y.len() == COLUMNS);
    let mut point = Vec::with_capacity(7);
    while w.len() > 1 {
        let mut c = [F::Extension::ZERO; 3];
        for (a, b) in w.chunks_exact(2).zip(y.chunks_exact(2)) {
            let dw = a[1] - a[0];
            let dy = b[1] - b[0];
            c[0] += a[0] * b[0];
            c[1] += a[0] * dy + dw * b[0];
            c[2] += dw * dy;
        }
        ensure!(
            sum == c[0].double() + c[1] + c[2],
            "joint sumcheck mismatch"
        );
        fs.observe_extension_elements::<D>(&c);
        let r = fs.get_extension_challenge::<D>();
        sum = c[0] + r * (c[1] + r * c[2]);
        point.push(r);
        for v in [&mut w, &mut y] {
            for j in 0..v.len() / 2 {
                v[j] = v[2 * j] + r * (v[2 * j + 1] - v[2 * j]);
            }
            v.truncate(v.len() / 2);
        }
    }
    ensure!(
        w[0] != F::Extension::ZERO && sum == w[0] * y[0],
        "degenerate joint terminal"
    );
    Ok((point, y[0]))
}

/// Start from the Fiat-Shamir state after all ten tensor values. Work on
/// a fork. Bind the resulting point and answer before drawing FRI alpha.
pub(super) fn requests<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    mut fs: Challenger<F, C::Hasher>,
    z: F::Extension,
    plan: &Plan<F::Extension>,
    claims: &FriOpenings<F, D>,
    root: [F; 8],
) -> Result<Requests> {
    ensure!(
        D == 2
            && claims.batches.len() == 2
            && claims.batches[0].values.len() == 126
            && claims.batches[1].values.len() == 2,
        "joint claims"
    );
    for &byte in b"KP/JOINT/SUMCHECK/1" {
        fs.observe_element(F::from_canonical_u8(byte));
    }
    fs.observe_elements(&root);
    let lambda = fs.get_n_extension_challenges::<D>(GROUPS);
    let y = claims
        .batches
        .iter()
        .flat_map(|b| b.values.iter().copied())
        .collect::<Vec<_>>();
    let mut w = vec![F::Extension::ZERO; COLUMNS];
    let mut sum = F::Extension::ZERO;
    for (i, (a, b)) in lambda.into_iter().zip(plan.values()).enumerate() {
        ensure!(a != F::Extension::ZERO, "zero joint weight");
        let (batch, start, row) = plan.functional(i);
        let offset = if batch == 0 { start } else { 126 + start };
        let source = &y[offset..offset + row.len()];
        ensure!(
            source
                .iter()
                .zip(row)
                .map(|(&v, &r)| v * r)
                .sum::<F::Extension>()
                == b,
            "joint functional"
        );
        sum += a * b;
        for (dst, &coefficient) in w[offset..].iter_mut().zip(row) {
            *dst += a * coefficient;
        }
    }
    let (column, answer) = reduce::<F, C, D>(&mut fs, w, y, sum)?;
    let encode = |x: F::Extension| {
        let limbs = x.to_basefield_array();
        [limbs[0].to_canonical_u64(), limbs[1].to_canonical_u64()]
    };
    let mut point = Vec::with_capacity(ROW_BITS + column.len());
    let mut a = z;
    let mut scale = F::Extension::ONE;
    for _ in 0..ROW_BITS {
        let denom = F::Extension::ONE + a;
        ensure!(denom != F::Extension::ZERO);
        scale *= denom;
        point.push(encode(a / denom));
        a *= a;
    }
    ensure!(a != F::Extension::ONE && scale * (z - F::Extension::ONE) == a - F::Extension::ONE);
    point.extend(column.into_iter().map(encode));
    Ok(Requests {
        root: root.map(|x| x.to_canonical_u64()),
        point,
        value: encode(answer / scale),
    })
}

impl Requests {
    // Exactly 22 quadratic coordinates and the normalized answer. Use the
    // native low-axis-first order here, before conversion to the PCS API.
    pub(super) fn bind<F: RichField, H: crate::plonk::config::Hasher<F>>(
        &self,
        fs: &mut Challenger<F, H>,
    ) {
        for &words in self.point.iter().chain(core::iter::once(&self.value)) {
            fs.observe_elements(&words.map(F::from_canonical_u64));
        }
    }

    pub(super) fn prove(&self, committed: Committed) -> Result<()> {
        ensure!(PHASE.get() == Phase::Measuring && committed.commitment() == self.root);
        let record = committed.prove_record(std::slice::from_ref(&self.point), &[self.value])?;
        READY.set(Some(record));
        PHASE.set(Phase::Complete);
        Ok(())
    }

    /// Verify a single terminal evaluation against the signed commitment.
    pub fn check(&self, bytes: &[u8]) -> Result<()> {
        whir_adapter::verify_record(
            bytes,
            self.root,
            std::slice::from_ref(&self.point),
            &[self.value],
        )
    }
}
