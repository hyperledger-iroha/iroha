//! Paired sumcheck update. Two adjacent bit pairs fit in 38 routed wires.
//! The two generator stages separate prediction from Fiat–Shamir folding.
use crate::{
    field::extension::{Extendable, FieldExtension},
    gates::{gate::Gate, util::StridedConstraintConsumer},
    hash::hash_types::RichField,
    iop::{
        ext_target::ExtensionTarget as Ext,
        generator::{GeneratedValues, SimpleGenerator, WitnessGeneratorRef},
        target::Target,
        witness::{PartitionWitness, Witness, WitnessWrite},
    },
    plonk::{
        circuit_builder::CircuitBuilder,
        circuit_data::CommonCircuitData,
        vars::{EvaluationTargets, EvaluationVars, EvaluationVarsBase},
    },
    util::serialization::{Buffer, IoError, IoResult, Read, Write},
};
use core::ops::{Add, Mul, Range, Sub};

// Extension slots 0..8 hold w0,w1,y0,y1 twice. Slots 8..11 hold
// accumulated coefficients, 11 holds the round challenge, and slots
// 12..19 are the three updated coefficients and the two folded pairs.
const ACC: usize = 8;
const R: usize = 11;
const OUT: usize = 12;
const FOLDS: usize = 15;
const END: usize = 19;
fn wires<const D: usize>(i: usize) -> Range<usize> {
    D * i..D * (i + 1)
}

fn accumulate<T>(v: impl Fn(usize) -> T) -> [T; 3]
where
    T: Copy + Mul<Output = T> + Add<Output = T> + Sub<Output = T>,
{
    let mut c = [v(ACC), v(ACC + 1), v(ACC + 2)];
    for i in [0, 4] {
        let (a, b, u, t) = (v(i), v(i + 1), v(i + 2), v(i + 3));
        let left = a * u;
        let quadratic = (b - a) * (t - u);
        c[0] = c[0] + left;
        c[1] = c[1] + (b * t - left - quadratic);
        c[2] = c[2] + quadratic;
    }
    c
}
fn folded<T>(v: impl Fn(usize) -> T) -> [T; 4]
where
    T: Copy + Mul<Output = T> + Add<Output = T> + Sub<Output = T>,
{
    core::array::from_fn(|j| v(2 * j) + v(R) * (v(2 * j + 1) - v(2 * j)))
}

/// Two adjacent extension pairs in each vector and three running coefficients.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PairedGate<const D: usize>;

impl<F: RichField + Extendable<D>, const D: usize> Gate<F, D> for PairedGate<D> {
    fn id(&self) -> String {
        format!("JointPaired<{D}>")
    }
    fn serialize(&self, _: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        Ok(())
    }
    fn deserialize(_: &mut Buffer, c: &CommonCircuitData<F, D>) -> IoResult<Self> {
        if D != 2 || D * END > c.config.num_routed_wires || D * END > c.config.num_wires {
            return Err(IoError);
        }
        Ok(Self)
    }
    fn eval_unfiltered(&self, vars: EvaluationVars<F, D>) -> Vec<F::Extension> {
        let v = |i| vars.get_local_ext_algebra(wires::<D>(i));
        accumulate(v)
            .into_iter()
            .chain(folded(v))
            .enumerate()
            .flat_map(|(j, x)| (v(OUT + j) - x).to_basefield_array())
            .collect()
    }
    fn eval_unfiltered_base_one(
        &self,
        vars: EvaluationVarsBase<F>,
        mut out: StridedConstraintConsumer<F>,
    ) {
        let v = |i| vars.get_local_ext(wires::<D>(i));
        for (j, x) in accumulate(v).into_iter().chain(folded(v)).enumerate() {
            out.many((v(OUT + j) - x).to_basefield_array());
        }
    }
    fn eval_unfiltered_circuit(
        &self,
        b: &mut CircuitBuilder<F, D>,
        vars: EvaluationTargets<D>,
    ) -> Vec<Ext<D>> {
        let v = |i| vars.get_local_ext_algebra(wires::<D>(i));
        let mut c = [v(ACC), v(ACC + 1), v(ACC + 2)];
        let mut folded = [v(R); 4];
        for (j, i) in [0, 4].into_iter().enumerate() {
            let dw = b.sub_ext_algebra(v(i + 1), v(i));
            let dy = b.sub_ext_algebra(v(i + 3), v(i + 2));
            let left = b.mul_ext_algebra(v(i), v(i + 2));
            let quad = b.mul_ext_algebra(dw, dy);
            c[0] = b.add_ext_algebra(c[0], left);
            c[1] = b.mul_add_ext_algebra(v(i + 1), v(i + 3), c[1]);
            c[1] = b.sub_ext_algebra(c[1], left);
            c[1] = b.sub_ext_algebra(c[1], quad);
            c[2] = b.add_ext_algebra(c[2], quad);
            folded[2 * j] = b.mul_add_ext_algebra(v(R), dw, v(i));
            folded[2 * j + 1] = b.mul_add_ext_algebra(v(R), dy, v(i + 2));
        }
        c.into_iter()
            .chain(folded)
            .enumerate()
            .flat_map(|(j, x)| b.sub_ext_algebra(v(OUT + j), x).to_ext_target_array())
            .collect()
    }
    fn generators(&self, row: usize, _: &[F]) -> Vec<WitnessGeneratorRef<F, D>> {
        vec![
            WitnessGeneratorRef::new(Stage::<D, false> { row }.adapter()),
            WitnessGeneratorRef::new(Stage::<D, true> { row }.adapter()),
        ]
    }
    fn num_wires(&self) -> usize {
        D * END
    }
    fn num_constraints(&self) -> usize {
        D * (END - OUT)
    }
    fn num_constants(&self) -> usize {
        0
    }
    fn degree(&self) -> usize {
        2
    }
}

#[derive(Clone, Debug)]
struct Stage<const D: usize, const SECOND: bool> {
    row: usize,
}
impl<F: RichField + Extendable<D>, const D: usize, const SECOND: bool> SimpleGenerator<F, D>
    for Stage<D, SECOND>
{
    fn id(&self) -> String {
        format!("JointPairedStage<{D},{SECOND}>")
    }
    fn dependencies(&self) -> Vec<Target> {
        let extra = if SECOND { R..R + 1 } else { ACC..R };
        (0..ACC)
            .chain(extra)
            .flat_map(wires::<D>)
            .map(|i| Target::wire(self.row, i))
            .collect()
    }
    fn run_once(
        &self,
        w: &PartitionWitness<F>,
        out: &mut GeneratedValues<F>,
    ) -> anyhow::Result<()> {
        let t = |i| Ext::<D>::from_range(self.row, wires::<D>(i));
        let v = |i| w.get_extension_target(t(i));
        if SECOND {
            for (j, x) in folded(v).into_iter().enumerate() {
                out.set_extension_target(t(FOLDS + j), x)?;
            }
        } else {
            for (j, x) in accumulate(v).into_iter().enumerate() {
                out.set_extension_target(t(OUT + j), x)?;
            }
        }
        Ok(())
    }
    fn serialize(&self, dst: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        dst.write_usize(self.row)
    }
    fn deserialize(src: &mut Buffer, c: &CommonCircuitData<F, D>) -> IoResult<Self> {
        let row = src.read_usize()?;
        if row >= c.degree() {
            return Err(IoError);
        }
        Ok(Self { row })
    }
}

/// Fold one complete round with r connected to the transcript *after* its
/// three coefficients have been absorbed. The final short row is zero-padded.
pub fn round<F: RichField + Extendable<D>, const D: usize>(
    b: &mut CircuitBuilder<F, D>,
    w: &mut Vec<Ext<D>>,
    y: &mut Vec<Ext<D>>,
    r: Ext<D>,
) -> [Ext<D>; 3] {
    assert_eq!(D, 2);
    assert!(b.config.num_routed_wires >= END * D && b.config.num_wires >= END * D);
    assert_eq!(w.len(), y.len());
    assert!(w.len() >= 2 && w.len().is_power_of_two());
    let zero = b.zero_extension();
    let mut c = [zero; 3];
    for i in (0..w.len()).step_by(4) {
        let row = b.add_gate(PairedGate::<D>, vec![]);
        let t = |j| Ext::from_range(row, wires::<D>(j));
        for j in 0..2 {
            for k in 0..2 {
                let at = i + 2 * j + k;
                b.connect_extension(w.get(at).copied().unwrap_or(zero), t(4 * j + k));
                b.connect_extension(y.get(at).copied().unwrap_or(zero), t(4 * j + 2 + k));
            }
        }
        b.connect_extension(r, t(R));
        for (j, a) in c.iter_mut().enumerate() {
            b.connect_extension(*a, t(ACC + j));
            *a = t(OUT + j);
        }
        for j in 0..2 {
            if i + 2 * j < w.len() {
                w[i / 2 + j] = t(FOLDS + 2 * j);
                y[i / 2 + j] = t(FOLDS + 2 * j + 1);
            }
        }
    }
    w.truncate(w.len() / 2);
    y.truncate(y.len() / 2);
    c
}
