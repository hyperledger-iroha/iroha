//! Constrain both reconstructed parents in the same authorized Receive.
//! The outer FRI proof is terminal. TODO: close the cycle over a common
//! geometry and keys before considering any protocol use.

use super::*;
use crate::{
    authorization::Signature,
    codec,
    relation::{self, Inputs, Step},
};
use plonky2::{iop::generator::generate_partial_witness, plonk::circuit_data::VerifierCircuitData};

const CREDIT: &[u8; 8] = b"KP2RC001";

/// Test-local outer verifier. All proof dimensions follow from the key
/// of the locally built circuit. No prior proof or peer-supplied key is used.
pub(crate) struct ReceiveVerifier {
    key: VerifierCircuitData<F, Config, 2>,
}

impl ReceiveVerifier {
    pub(crate) fn read(&self, encoded: &[u8]) -> Result<Statement> {
        let wire = decode(encoded)?;
        ensure!(
            wire.version == 1
                && wire.transcript.len() == CREDIT.len() + STATEMENT_BYTES
                && wire.transcript.starts_with(CREDIT),
            "wrong Receive study"
        );
        let inputs = wire.statement()?;
        let mut raw = wire.openings;
        raw.extend_from_slice(&(WIDTH as u64).to_le_bytes());
        raw.extend_from_slice(&bytes(&inputs));
        let proof = codec::decode_from_common(&raw, &self.key.common)?;
        self.key.verify(proof)?;
        let state = Statement::parse(&inputs)?;
        ensure!(state.op == relation::RECEIVE);
        Ok(state)
    }
}

// Both parties compile the same witnessless circuit. Only the monetary
// statement is public. Both sets of parent inputs stay private.
fn circuit_for_receive(v: &Verifier) -> Result<(B, [ParentTargets; 2], Inputs)> {
    plonk::geometry(v)?;
    let mut b = B::new(config());
    b.set_domain_separator(
        b"KP/BATCH/RECEIVE/1"
            .iter()
            .copied()
            .map(F::from_canonical_u8)
            .collect(),
    );
    let parents = [(); 2].map(|_| {
        let inputs = b.add_virtual_target_arr::<WIDTH>();
        ParentTargets::new(v, &mut b, inputs)
    });
    let parent_rows = b.num_gates();
    let transition = Inputs::new(&mut b);
    let (active, receive) = transition.constrain(&mut b, &parents[0].inputs, &parents[1].inputs);
    b.assert_one(active.target);
    b.assert_one(receive.target);
    let rows = b.num_gates();
    ensure!(b.num_public_inputs() == WIDTH && rows < 4 * N);
    println!(
        "receive_circuit parents={parent_rows} transition={} rows={rows} budget={N}",
        rows - parent_rows
    );
    Ok((b, parents, transition))
}

impl Verifier {
    pub(crate) fn test_verify_batched_credit(&self, proof: &[u8]) -> Result<Statement> {
        let (b, _, _) = circuit_for_receive(self)?;
        let key = b.build_verifier::<Config>();
        ensure!(key.common.degree() <= 4 * N && key.common.config.zero_knowledge);
        ReceiveVerifier { key }.read(proof)
    }

    pub(crate) fn test_batched_receive(
        &self,
        parents: [&[u8]; 2],
        owner: &relation::Opening,
        step: &Step,
        signature: &Signature,
        expected: &Statement,
    ) -> Result<(Vec<u8>, ReceiveVerifier)> {
        ensure!(step.op == relation::RECEIVE && expected.op == relation::RECEIVE);
        let (b, targets, transition) = circuit_for_receive(self)?;
        let mut pw = PartialWitness::new();
        let paths = targets.each_ref().map(|parent| {
            // One private source path and the fixed path for each parent.
            [0, 4].map(|i| parent.opening.rows[0][i].path.siblings[0].elements[0])
        });
        for (encoded, targets) in parents.into_iter().zip(targets) {
            let parent = verify(self, &decode(encoded)?)?.parent;
            parent.assign(self, &mut pw, targets)?;
        }
        let data = b.build::<Config>();
        ensure!(data.common.degree() <= 4 * N && data.common.config.zero_knowledge);
        println!("receive_padded rows={}", data.common.degree());
        // Check the actual circuit assignment with the original signature
        // and both genuine parents, independently of native intent checks.
        let rejects = |bad| generate_partial_witness(bad, &data.prover_only, &data.common).is_err();
        for changed in [
            Step {
                amount: step.amount ^ 1,
                ..*step
            },
            Step {
                fee: step.fee ^ 1,
                ..*step
            },
            Step {
                balance: step.balance ^ 1,
                ..*step
            },
            Step {
                peer: owner.slot,
                ..*step
            },
        ] {
            let mut bad = pw.clone();
            transition.set(&mut bad, owner, &changed, signature)?;
            ensure!(rejects(bad), "altered Receive witness was assigned");
        }
        transition.set(&mut pw, owner, step, signature)?;
        for t in paths.into_iter().flatten() {
            let mut bad = pw.clone();
            *bad.target_values.get_mut(&t).context("missing path word")? += F::ONE;
            ensure!(rejects(bad), "altered parent path was assigned");
        }
        println!("receive_assignments_rejected terms=4 private_paths=2 fixed_paths=2");
        let proof = data.prove(pw)?;
        let key = data.verifier_data();
        drop(data);
        key.verify(proof.clone())?;
        ensure!(&Statement::parse(&proof.public_inputs)? == expected);
        // Carry the public statement only once, projected against the signed Send.
        let mut body = proof.to_bytes();
        let raw_bytes = body.len();
        body.truncate(
            raw_bytes
                .checked_sub(8 * (1 + WIDTH))
                .context("short outer proof")?,
        );
        let wire = CompactProofV1::project(CREDIT.to_vec(), &proof.public_inputs, body)?;
        drop(proof);
        let verifier = ReceiveVerifier { key };
        let encoded = norito::encode_canonical(&wire)?;
        ensure!(&verifier.read(&encoded)? == expected);
        let mut changed = wire;
        changed.openings[0] ^= 1;
        ensure!(verifier.read(&norito::encode_canonical(&changed)?).is_err());
        changed.openings[0] ^= 1;
        changed.openings.push(0);
        ensure!(verifier.read(&norito::encode_canonical(&changed)?).is_err());
        changed.openings.pop();
        changed.heads[0] ^= 1;
        ensure!(changed.statement().is_ok());
        ensure!(verifier.read(&norito::encode_canonical(&changed)?).is_err());
        println!("receive_verified raw_bytes={raw_bytes} public_inputs={WIDTH} rejected=3");
        Ok((encoded, verifier))
    }
}
