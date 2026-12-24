//! Differential checks of the staged paired sumcheck gate and its witness wiring.

use crate::suite::{Config, config};
use anyhow::Result;
use plonky2::{
    field::{
        extension::{Extendable, FieldExtension},
        goldilocks_field::GoldilocksField as F,
        types::Field,
    },
    gates::{gate::Gate, gate_testing::test_low_degree},
    hash::hash_types::HashOut,
    iop::witness::{PartialWitness, WitnessWrite},
    plonk::{
        circuit_builder::CircuitBuilder,
        paired::{PairedGate, round},
        vars::{EvaluationTargets, EvaluationVars, EvaluationVarsBaseBatch},
    },
    util::serialization::Buffer,
};

type E = <F as Extendable<2>>::Extension;
type Builder = CircuitBuilder<F, 2>;

#[test]
fn dimensions_and_recursive_evaluator_match() -> Result<()> {
    let gate = PairedGate::<2>;
    assert_eq!(<PairedGate<2> as Gate<F, 2>>::num_wires(&gate), 38);
    assert_eq!(<PairedGate<2> as Gate<F, 2>>::num_constraints(&gate), 14);
    assert_eq!(<PairedGate<2> as Gate<F, 2>>::degree(&gate), 2);
    test_low_degree::<F, _, 2>(gate);
    let mut b = Builder::new(config());
    let mut pw = PartialWitness::new();
    let wires = (0..38).map(data).collect::<Vec<_>>();
    let symbolic = b.add_virtual_extension_targets(wires.len());
    pw.set_extension_targets(&symbolic, &wires)?;
    let hash = HashOut::ZERO;
    let expected = gate.eval_unfiltered(EvaluationVars {
        local_constants: &[],
        local_wires: &wires,
        public_inputs_hash: &hash,
    });
    let hash_t = b.constant_hash(hash);
    let result = gate.eval_unfiltered_circuit(
        &mut b,
        EvaluationTargets {
            local_constants: &[],
            local_wires: &symbolic,
            public_inputs_hash: &hash_t,
        },
    );
    pw.set_extension_targets(&result, &expected)?;
    let circuit = b.build::<Config>();
    circuit.verify(circuit.prove(pw)?)
}

fn data(i: usize) -> E {
    let a = F::from_canonical_usize(i + 2);
    E::from_basefield_array([a * a + F::TWO, -a])
}
fn update(c: &mut [E; 3], a: E, b: E, u: E, t: E, r: E) -> [E; 2] {
    let dw = b - a;
    let dy = t - u;
    c[0] += a * u;
    c[1] += a * dy + dw * u;
    c[2] += dw * dy;
    [a + r * dw, u + r * dy]
}

#[test]
fn all_38_wires_checked_against_independent_arithmetic() {
    let mut x: [E; 19] = core::array::from_fn(data);
    let mut c = [x[8], x[9], x[10]];
    for i in [0, 4] {
        let f = update(&mut c, x[i], x[i + 1], x[i + 2], x[i + 3], x[11]);
        x[15 + i / 2..17 + i / 2].copy_from_slice(&f);
    }
    x[12..15].copy_from_slice(&c);
    let row: [F; 38] = x
        .into_iter()
        .flat_map(|a| FieldExtension::<2>::to_basefield_array(&a))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut cases = vec![row];
    for i in 0..38 {
        let mut changed = row;
        changed[i] += F::ONE;
        cases.push(changed);
    }
    let hash = HashOut::ZERO;
    let wires = (0..38)
        .flat_map(|i| cases.iter().map(move |r| r[i]))
        .collect::<Vec<_>>();
    let batch = EvaluationVarsBaseBatch::new(cases.len(), &[], &wires, &hash);
    let constraints = PairedGate::<2>.eval_unfiltered_base_batch(batch);
    assert_eq!(constraints.len(), 14 * cases.len());
    for (i, row) in cases.iter().enumerate() {
        let result: [F; 14] = core::array::from_fn(|j| constraints[i + j * cases.len()]);
        assert_eq!(result == [F::ZERO; 14], i == 0, "case {i}");
        let native = PairedGate::<2>.eval_unfiltered(EvaluationVars {
            local_constants: &[],
            local_wires: &row.map(E::from),
            public_inputs_hash: &hash,
        });
        assert_eq!(native, result.map(E::from));
    }
}

#[test]
fn all_seven_rounds_with_dependent_challenges_prove_and_verify() -> Result<()> {
    let mut b = Builder::new(config());
    let mut pw = PartialWitness::new();
    let mut w = b.add_virtual_extension_targets(128);
    let mut y = b.add_virtual_extension_targets(128);
    let mut wn = (0..128).map(data).collect::<Vec<_>>();
    let mut yn = (128..256).map(data).collect::<Vec<_>>();
    pw.set_extension_targets(&w, &wn)?;
    pw.set_extension_targets(&y, &yn)?;
    let mut expected = Vec::new();
    for n in [128usize, 64, 32, 16, 8, 4, 2] {
        let r = b.add_virtual_extension_target();
        let before = b.num_gates();
        let c = round(&mut b, &mut w, &mut y, r);
        assert_eq!(b.num_gates() - before, n.div_ceil(4));
        // Force the second generator to wait on every coefficient.
        let t = b.mul_add_extension(c[2], c[1], c[0]);
        b.connect_extension(r, t);
        let mut cn = [E::ZERO; 3];
        for j in (0..n).step_by(2) {
            update(&mut cn, wn[j], wn[j + 1], yn[j], yn[j + 1], E::ZERO);
        }
        let rn = cn[2] * cn[1] + cn[0];
        for v in [&mut wn, &mut yn] {
            for i in 0..n / 2 {
                v[i] = v[2 * i] + rn * (v[2 * i + 1] - v[2 * i]);
            }
            v.truncate(n / 2);
        }
        for (x, a) in c.into_iter().zip(cn) {
            b.register_public_inputs(&x.0);
            expected.extend(FieldExtension::<2>::to_basefield_array(&a));
        }
    }
    for (x, a) in [(w[0], wn[0]), (y[0], yn[0])] {
        b.register_public_inputs(&x.0);
        expected.extend(FieldExtension::<2>::to_basefield_array(&a));
    }
    let data = b.build::<Config>();
    let proof = data.prove(pw)?;
    assert_eq!(proof.public_inputs, expected);
    data.verify(proof.clone())?;
    for lane in 0..46 {
        let mut altered = proof.clone();
        altered.public_inputs[lane] += F::ONE;
        assert!(data.verify(altered).is_err());
    }
    let mut bytes = Vec::new();
    PairedGate::<2>.serialize(&mut bytes, &data.common).unwrap();
    let read = |common| PairedGate::<2>::deserialize(&mut Buffer::new(&bytes), common);
    assert_eq!(read(&data.common).unwrap(), PairedGate::<2>);
    let mut narrow = data.common.clone();
    narrow.config.num_routed_wires = 37;
    assert!(read(&narrow).is_err());
    Ok(())
}
