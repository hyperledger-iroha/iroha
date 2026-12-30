//! In-process cost probe for an independent HidingWhirPcs opening on the
//! live Send polynomials. Never changes the accepted proof or its transcript.
//! Only the local CLI arms this measurement. Nothing here authorizes a spend.

use crate::{
    field::{
        extension::{Extendable, FieldExtension},
        types::Field,
    },
    fri::oracle::PolynomialBatch,
    hash::hash_types::RichField,
    iop::challenger::Challenger,
    plonk::config::GenericConfig,
};
use anyhow::{ensure, Result};
use std::{cell::Cell, time::Instant};
use whir_adapter::Committed;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Idle,
    Requested,
    Measuring,
    Complete,
}
thread_local! { static PHASE: Cell<Phase> = const { Cell::new(Phase::Idle) }; }

/// Run on the calling thread exactly once, restricted to the first live Send.
pub fn measure<T>(op: impl FnOnce() -> Result<T>) -> Result<(T, Records)> {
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
    ensure!(PHASE.get() == Phase::Complete, "Send measurement missing");
    Ok((
        result,
        READY
            .take()
            .ok_or_else(|| anyhow::anyhow!("no verified openings"))?,
    ))
}

pub(super) fn begin() -> bool {
    if PHASE.get() == Phase::Requested {
        PHASE.set(Phase::Measuring);
        return true;
    }
    false
}

pub(super) fn commit<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    table: &PolynomialBatch<F, C, D>,
    label: &str,
    columns: usize,
) -> Result<Committed> {
    ensure!(D == 2 && F::ORDER == 0xffff_ffff_0000_0001);
    ensure!(table.polynomials.len() == columns && table.degree_log == 15);
    let n = 1usize << 15;
    let mut coeffs = Vec::with_capacity(n * columns.next_power_of_two());
    for p in &table.polynomials {
        ensure!(p.coeffs.len() == n);
        coeffs.extend(p.coeffs.iter().map(|c| c.to_canonical_u64()));
    }
    coeffs.resize(n * columns.next_power_of_two(), 0);
    let start = Instant::now();
    let result = whir_adapter::commit(coeffs)?;
    println!(
        "hiding_commit={label} columns={columns} rows={n} wall_us={}",
        start.elapsed().as_micros()
    );
    Ok(result)
}

/// One public commitment root and a bounded canonical proof.
pub type Record = ([u64; 8], Vec<u8>);
/// Wires, permutation products, quotient and fixed tables in protocol order.
pub type Records = [Record; 4];
/// Bound checked before reading the proof bodies.
pub const MAX_RECORD_BYTES: usize = whir_adapter::MAX_RECORD_BYTES;
thread_local! {static READY: Cell<Option<Records>> = const { Cell::new(None) };}
type Words = [u64; 2];
/// Locally reconstructed opening arguments for a verified Send.
#[derive(Debug)]
pub struct Requests {
    points: [Vec<Vec<Words>>; 4],
    values: [Vec<Words>; 4],
}
pub(super) fn requests<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    mut fs: Challenger<F, C::Hasher>,
    z: F::Extension,
    claims: [F::Extension; 10],
) -> Result<Requests> {
    ensure!(D == 2);
    let encode = |v: F::Extension| {
        let limbs = v.to_basefield_array();
        [limbs[0].to_canonical_u64(), limbs[1].to_canonical_u64()]
    };
    let widths = [53usize, 10, 16, 2, 47];
    for &x in b"KP/TENSOR/BASIS/1" {
        fs.observe_element(F::from_canonical_u8(x));
    }
    fs.observe_element(F::from_canonical_usize(15));
    for n in widths {
        fs.observe_element(F::from_canonical_usize(n));
    }
    let mut points: [Vec<Vec<[u64; 2]>>; 4] = core::array::from_fn(|_| Vec::new());
    let mut values: [Vec<[u64; 2]>; 4] = core::array::from_fn(|_| Vec::new());
    let gz = F::Extension::primitive_root_of_unity(15) * z;
    for (i, value) in claims.into_iter().enumerate() {
        let group = i % 5;
        let oracle = [0, 1, 2, 1, 3][group];
        let mut a = if group == 3 { gz } else { z };
        let mut point = Vec::with_capacity(21);
        for _ in 0..15 {
            ensure!(a != -F::Extension::ONE);
            point.push(encode(a / (a + F::Extension::ONE)));
            a *= a;
        }
        let bits = widths[group].next_power_of_two().ilog2();
        for _ in 0..bits {
            point.push(encode(fs.get_extension_challenge::<D>()));
        }
        if group == 3 {
            point.resize(19, [0, 0]);
        }
        points[oracle].push(point);
        values[oracle].push(encode(value));
    }

    Ok(Requests { points, values })
}

pub(super) fn verify<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    fs: Challenger<F, C::Hasher>,
    z: F::Extension,
    claims: [F::Extension; 10],
    commitments: [Committed; 4],
) -> Result<()> {
    ensure!(PHASE.get() == Phase::Measuring && D == 2);

    let Requests { points, values } = requests::<F, C, D>(fs, z, claims)?;
    let mut out = Vec::new();
    for (i, c) in commitments.into_iter().enumerate() {
        let label = ["wires", "products", "quotient", "fixed"][i];
        let start = Instant::now();
        println!(
            "hiding_open={label} points={} variables={}",
            points[i].len(),
            points[i][0].len()
        );
        let root = c.commitment();
        let proof = c.prove_record(&points[i], &values[i])?;
        ensure!(proof.len() <= MAX_RECORD_BYTES);
        whir_adapter::verify_record(&proof, root, &points[i], &values[i])?;
        println!("verified_wire={label} record_bytes={}", proof.len());
        out.push((root, proof));
        println!(
            "hiding_verified={label} wall_us={}",
            start.elapsed().as_micros()
        );
    }
    READY.set(Some(
        out.try_into()
            .map_err(|_| anyhow::anyhow!("expected four records"))?,
    ));
    PHASE.set(Phase::Complete);
    Ok(())
}

impl Requests {
    /// Verify all four records against the projections computed locally.
    pub fn check(&self, records: &Records) -> Result<()> {
        for (i, (root, body)) in records.iter().enumerate() {
            whir_adapter::verify_record(body, *root, &self.points[i], &self.values[i])?;
        }
        Ok(())
    }
}
