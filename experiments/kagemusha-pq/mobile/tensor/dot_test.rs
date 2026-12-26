//! Differential checks of the staged dot-product gate and its witness wiring.

use anyhow::Result;
use plonky2::{
    field::{
        extension::{Extendable, FieldExtension},
        goldilocks_field::GoldilocksField as F,
        types::Field,
    },
    gates::{
        gate::Gate,
        gate_testing::{test_eval_fns, test_low_degree},
    },
    hash::hash_types::HashOut,
    iop::witness::{PartialWitness, WitnessWrite},
    plonk::{
        circuit_builder::CircuitBuilder,
        circuit_data::CircuitConfig,
        config::PoseidonGoldilocksConfig as Config,
        dot::{DotGate, dot},
        vars::{EvaluationVars, EvaluationVarsBaseBatch},
    },
    util::serialization::Buffer,
};

type E = <F as Extendable<2>>::Extension;
type Builder = CircuitBuilder<F, 2>;

#[test]
fn quadratic_constraints_match_native_base_and_recursive_evaluation() -> Result<()> {
    let gate = DotGate::<2>;
    assert_eq!(<DotGate<2> as Gate<F, 2>>::num_wires(&gate), 40);
    assert_eq!(<DotGate<2> as Gate<F, 2>>::num_constants(&gate), 0);
    assert_eq!(<DotGate<2> as Gate<F, 2>>::num_constraints(&gate), 2);
    assert_eq!(<DotGate<2> as Gate<F, 2>>::degree(&gate), 2);
    test_low_degree::<F, _, 2>(gate);
    test_eval_fns::<F, Config, _, 2>(gate)
}

#[test]
fn both_lanes_bind_every_wire_in_strided_batches() {
    // Start with the independent extension-field expression for one full
    // nonzero row. Then change each input, accumulator or output separately.
    let mut row: [F; 40] = core::array::from_fn(|i| F::from_canonical_usize(i + 1));
    let pair = |i| E::from_basefield_array([row[i], row[i + 1]]);
    let sum = (0..12).fold(pair(36), |acc, i| {
        acc + E::from(row[3 * i]) * pair(3 * i + 1)
    });
    row[38..].copy_from_slice(&FieldExtension::<2>::to_basefield_array(&sum));
    let mut cases = vec![row];
    for i in 0..40 {
        let mut changed = row;
        changed[i] += F::ONE;
        cases.push(changed);
    }
    let hash = HashOut::ZERO;
    let wires = (0..40)
        .flat_map(|i| cases.iter().map(move |r| r[i]))
        .collect::<Vec<_>>();
    let batch = EvaluationVarsBaseBatch::new(cases.len(), &[], &wires, &hash);
    let constraints = DotGate::<2>.eval_unfiltered_base_batch(batch);
    assert_eq!(constraints.len(), 2 * cases.len());
    for (i, row) in cases.iter().enumerate() {
        let result = [constraints[i], constraints[i + cases.len()]];
        assert_eq!(result == [F::ZERO; 2], i == 0);
        let native = DotGate::<2>.eval_unfiltered(EvaluationVars {
            local_constants: &[],
            local_wires: &row.map(E::from),
            public_inputs_hash: &hash,
        });
        assert_eq!(native, result.map(E::from));
    }
}

#[test]
fn dynamic_weights_and_partial_rows_match_extension_arithmetic() -> Result<()> {
    let mut config = CircuitConfig::standard_recursion_config();
    config.num_routed_wires = 40;
    let mut builder = Builder::new(config);
    let mut pw = PartialWitness::new();
    let mut expected = Vec::new();
    for len in [
        0, 1, 2, 10, 11, 12, 13, 16, 24, 25, 46, 47, 53, 125, 126, 127, 128,
    ] {
        let values = builder.add_virtual_targets(len);
        let weights = builder.add_virtual_extension_targets(len);
        let mut sum = E::ZERO;
        for (i, (&x, &w)) in values.iter().zip(&weights).enumerate() {
            let a = F::from_canonical_usize(i + 1);
            let scalar = if i % 2 == 0 { a } else { -a };
            let weight = E::from_basefield_array([-a * a, a + F::TWO]);
            pw.set_target(x, scalar)?;
            pw.set_extension_target(w, weight)?;
            sum += E::from(scalar) * weight;
        }
        let before = builder.num_gates();
        let result = dot(&mut builder, &values, &weights);
        assert_eq!(builder.num_gates() - before, len.div_ceil(12));
        builder.register_public_inputs(&result.0);
        expected.extend(FieldExtension::<2>::to_basefield_array(&sum));
    }
    let data = builder.build::<Config>();
    let proof = data.prove(pw)?;
    assert_eq!(proof.public_inputs, expected);
    data.verify(proof.clone())?;
    for lane in [0, 1] {
        let mut incorrect = proof.clone();
        incorrect.public_inputs[expected.len() - 2 + lane] += F::ONE;
        assert!(data.verify(incorrect).is_err());
    }
    let mut bytes = Vec::new();
    DotGate::<2>.serialize(&mut bytes, &data.common).unwrap();
    assert!(bytes.is_empty());
    let read = |common| DotGate::<2>::deserialize(&mut Buffer::new(&bytes), common);
    assert_eq!(read(&data.common).unwrap(), DotGate::<2>);
    let mut too_narrow = data.common.clone();
    too_narrow.config.num_routed_wires = 39;
    assert!(read(&too_narrow).is_err());
    Ok(())
}

#[test]
#[should_panic(expected = "dot product length mismatch")]
fn mismatched_lengths_cannot_truncate() {
    let mut builder = Builder::new(CircuitConfig::standard_recursion_config());
    let value = builder.add_virtual_target();
    dot(&mut builder, &[value], &[]);
}
