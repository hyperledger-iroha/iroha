//! Dot products of base-field values and dynamic extension-field weights.
//! Each lane of the result is a separate quadratic equation. With D = 2,
//! twelve triples and the two accumulators use exactly 40 routed wires.

use crate::{
    field::{extension::Extendable, types::Field},
    gates::{gate::Gate, util::StridedConstraintConsumer},
    hash::hash_types::RichField,
    iop::{
        ext_target::ExtensionTarget,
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

const TERMS: usize = 12;

/// Accumulate twelve base-field values weighted by routed extension elements.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DotGate<const D: usize>;

impl<const D: usize> DotGate<D> {
    const ACC: usize = TERMS * (D + 1);
    const OUT: usize = Self::ACC + D;
    const WIRES: usize = Self::OUT + D;

    fn accumulate<T: Field>(wire: impl Fn(usize) -> T) -> [T; D] {
        core::array::from_fn(|lane| {
            (0..TERMS).fold(wire(Self::ACC + lane), |acc, i| {
                let start = (D + 1) * i;
                acc.multiply_accumulate(wire(start), wire(start + 1 + lane))
            })
        })
    }
}

impl<F: RichField + Extendable<D>, const D: usize> Gate<F, D> for DotGate<D> {
    fn id(&self) -> String {
        format!("TensorDot12<{D}>")
    }

    // The gate tag and the circuit's extension degree fix the entire layout.
    fn serialize(&self, _: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        Ok(())
    }

    fn deserialize(_: &mut Buffer, common: &CommonCircuitData<F, D>) -> IoResult<Self> {
        if Self::WIRES > common.config.num_routed_wires || Self::WIRES > common.config.num_wires {
            return Err(IoError);
        }
        Ok(Self)
    }

    fn eval_unfiltered(&self, vars: EvaluationVars<F, D>) -> Vec<F::Extension> {
        let wires = vars.local_wires;
        Self::accumulate(|i| wires[i])
            .into_iter()
            .enumerate()
            .map(|(lane, sum)| wires[Self::OUT + lane] - sum)
            .collect()
    }

    fn eval_unfiltered_base_one(
        &self,
        vars: EvaluationVarsBase<F>,
        mut consumer: StridedConstraintConsumer<F>,
    ) {
        let wires = vars.local_wires;
        for (lane, sum) in Self::accumulate(|i| wires[i]).into_iter().enumerate() {
            consumer.one(wires[Self::OUT + lane] - sum);
        }
    }

    fn eval_unfiltered_circuit(
        &self,
        builder: &mut CircuitBuilder<F, D>,
        vars: EvaluationTargets<D>,
    ) -> Vec<ExtensionTarget<D>> {
        let wires = vars.local_wires;
        (0..D)
            .map(|lane| {
                let mut sum = wires[Self::ACC + lane];
                for i in 0..TERMS {
                    let start = (D + 1) * i;
                    sum = builder.mul_add_extension(wires[start], wires[start + 1 + lane], sum);
                }
                builder.sub_extension(wires[Self::OUT + lane], sum)
            })
            .collect()
    }

    fn generators(&self, row: usize, _: &[F]) -> Vec<WitnessGeneratorRef<F, D>> {
        vec![WitnessGeneratorRef::new(
            DotGenerator::<D> { row }.adapter(),
        )]
    }

    fn num_wires(&self) -> usize {
        Self::WIRES
    }

    fn num_constants(&self) -> usize {
        0
    }

    fn num_constraints(&self) -> usize {
        D
    }

    fn degree(&self) -> usize {
        2
    }
}

#[derive(Debug, Clone)]
struct DotGenerator<const D: usize> {
    row: usize,
}

impl<F: RichField + Extendable<D>, const D: usize> SimpleGenerator<F, D> for DotGenerator<D> {
    fn id(&self) -> String {
        format!("TensorDot12Generator<{D}>")
    }

    fn dependencies(&self) -> Vec<Target> {
        (0..DotGate::<D>::OUT)
            .map(|i| Target::wire(self.row, i))
            .collect()
    }

    fn run_once(
        &self,
        witness: &PartitionWitness<F>,
        out: &mut GeneratedValues<F>,
    ) -> anyhow::Result<()> {
        let wire = |i| Target::wire(self.row, i);
        let sums = DotGate::<D>::accumulate(|i| witness.get_target(wire(i)));
        for (lane, sum) in sums.into_iter().enumerate() {
            out.set_target(wire(DotGate::<D>::OUT + lane), sum)?;
        }
        Ok(())
    }

    fn serialize(&self, dst: &mut Vec<u8>, _: &CommonCircuitData<F, D>) -> IoResult<()> {
        dst.write_usize(self.row)
    }

    fn deserialize(src: &mut Buffer, common: &CommonCircuitData<F, D>) -> IoResult<Self> {
        let row = src.read_usize()?;
        if row >= common.degree() {
            return Err(IoError);
        }
        Ok(Self { row })
    }
}

/// Return the dot product, with the empty sum equal to zero. Both inputs are
/// routed through copy constraints. Unused terms in the final row are zero.
///
/// # Panics
/// The input lengths must agree and the gate must fit the routed width.
pub fn dot<F: RichField + Extendable<D>, const D: usize>(
    builder: &mut CircuitBuilder<F, D>,
    values: &[Target],
    weights: &[ExtensionTarget<D>],
) -> ExtensionTarget<D> {
    assert_eq!(values.len(), weights.len(), "dot product length mismatch");
    assert!(DotGate::<D>::WIRES <= builder.config.num_routed_wires);
    let zero = builder.zero();
    let zero_ext = builder.zero_extension();
    let mut acc = zero_ext;
    for (xs, ws) in values.chunks(TERMS).zip(weights.chunks(TERMS)) {
        let row = builder.add_gate(DotGate::<D>, vec![]);
        let ext = |start| ExtensionTarget::from_range(row, start..start + D);
        for i in 0..TERMS {
            let start = (D + 1) * i;
            builder.connect(xs.get(i).copied().unwrap_or(zero), Target::wire(row, start));
            builder.connect_extension(ws.get(i).copied().unwrap_or(zero_ext), ext(start + 1));
        }
        builder.connect_extension(acc, ext(DotGate::<D>::ACC));
        acc = ext(DotGate::<D>::OUT);
    }
    acc
}
