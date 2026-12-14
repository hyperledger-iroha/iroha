//! A single cyclic proof verifies the holder's last proof and, on Receive, the sender's proof.
//! Only a fixed key compiled here is available in place of an absent parent.

use crate::{
    B, F, codec,
    relation::{BOOT, Inputs, Opening, RECEIVE, Statement, Step, WIDTH},
    suite::{Config, config},
};
use anyhow::{Result, bail, ensure};
use plonky2::{
    field::types::Field,
    gates::noop::NoopGate,
    iop::{
        target::BoolTarget,
        witness::{PartialWitness, WitnessWrite},
    },
    plonk::{
        circuit_data::{
            CircuitData, CommonCircuitData, VerifierCircuitTarget, VerifierOnlyCircuitData,
        },
        proof::{ProofWithPublicInputs, ProofWithPublicInputsTarget},
    },
};

pub(crate) type Proof = ProofWithPublicInputs<F, Config, 2>;
type Parent = ProofWithPublicInputsTarget<2>;
type Data = CircuitData<F, Config, 2>;
type Common = CommonCircuitData<F, 2>;
type Key = VerifierOnlyCircuitData<Config, 2>;

struct Targets {
    step: Inputs,
    own: Parent,
    peer: Parent,
    key: VerifierCircuitTarget,
}

/// Locally compiled trusted proof parameters and the inactive-parent proof.
pub struct Engine {
    data: Data,
    targets: Targets,
    base: Proof,
    length: usize,
}

fn builder(role: u8) -> B {
    let mut b = B::new(config());
    // The backend digest does not commit the source of the gate constraints.
    // Bind the pinned suite and relation version, and separate the inactive key.
    let mut domain = b"IROHA-KAGEMUSHA-PQ/WALLET-1/QP-1.6.0/P2-OVERWRITE/ZK-43-3-1".to_vec();
    domain.push(role);
    b.set_domain_separator(domain.into_iter().map(F::from_canonical_u8).collect());
    b
}

fn blank(common: Option<&Common>, degree: usize) -> B {
    let mut b = builder(0);
    if let Some(c) = common {
        for gate in &c.gates {
            b.add_gate_to_gate_set(gate.clone());
        }
    }
    // Leave space for the blinders the ZK builder appends before power-of-two padding.
    while b.num_gates() <= degree / 2 {
        b.add_gate(NoopGate, vec![]);
    }
    b
}

fn base_builder(common: Option<&Common>, degree: usize) -> B {
    let mut b = blank(common, degree);
    b.add_virtual_public_input_arr::<WIDTH>();
    b.add_verifier_data_public_inputs();
    b
}

fn verify_parent(
    b: &mut B,
    p: &Parent,
    needed: BoolTarget,
    key: &VerifierCircuitTarget,
    base: &VerifierCircuitTarget,
    common: &Common,
) {
    // The public verifier key of every active child is constrained to the parent's.
    // The external verifier checks the top-level key against its own compilation.
    let words = key
        .circuit_digest
        .elements
        .into_iter()
        .chain(key.constants_sigmas_cap.0.iter().flat_map(|h| h.elements));
    assert_eq!(
        p.public_inputs.len(),
        WIDTH + 4 + key.constants_sigmas_cap.0.len() * 4
    );
    for (&inner, outer) in p.public_inputs[WIDTH..].iter().zip(words) {
        b.conditional_assert_eq(needed.target, inner, outer);
    }
    let selected = b.select_verifier_data(needed, key, base);
    b.verify_proof::<Config>(p, &selected, common);
}

fn build_step(common: &Common, base: Option<&Key>) -> (B, Targets) {
    let mut b = builder(1);
    b.add_gate_to_gate_set(plonky2::gates::gate::GateRef::new(
        plonky2::gates::constant::ConstantGate::new(config().num_constants),
    ));
    let own = b.add_virtual_proof_with_pis(common);
    let peer = b.add_virtual_proof_with_pis(common);
    let step = Inputs::new(&mut b);
    let (needs_own, needs_peer) = step.constrain(&mut b, &own.public_inputs, &peer.public_inputs);
    let key = b.add_verifier_data_public_inputs();
    let inactive = match base {
        Some(vk) => b.constant_verifier_data(vk),
        // Used only to size the circuit. No provisional verifier or proof is returned.
        None => b.add_virtual_verifier_data(common.config.fri_config.cap_height),
    };
    verify_parent(&mut b, &own, needs_own, &key, &inactive, common);
    verify_parent(&mut b, &peer, needs_peer, &key, &inactive, common);
    (
        b,
        Targets {
            step,
            own,
            peer,
            key,
        },
    )
}

impl Engine {
    /// Build both recursive verifiers and a fixed empty relation at identical geometry.
    /// Common data are derived locally, never from payment bytes.
    pub fn compile() -> Result<Self> {
        let (engine, _) = Self::compile_with_stats()?;
        Ok(engine)
    }

    /// As [Self::compile], returning the actual gate counts of each sizing pass.
    pub fn compile_with_stats() -> Result<(Self, Vec<usize>)> {
        let mut sizes = Vec::new();
        let mut shape = base_builder(None, 1 << 14)
            .build_with_options::<Config>(false)
            .common;
        for _ in 0..6 {
            let (b, _) = build_step(&shape, None);
            sizes.push(b.num_gates());
            ensure!(
                b.num_gates() < 1 << 16,
                "recursive circuit exceeded the local gate bound"
            );
            let measured = b.build_with_options::<Config>(false).common;
            ensure!(
                measured.degree() <= 1 << 16,
                "recursive proof exceeded the padded row bound"
            );
            if measured != shape {
                shape = measured;
                continue;
            }
            let (base_key, base) = {
                let base = base_builder(Some(&shape), shape.degree()).build::<Config>();
                ensure!(
                    base.common == shape,
                    "different inactive verifier shape {sizes:?} base degree={} gates={:?} target={} gates={:?}",
                    base.common.degree(),
                    base.common.gates,
                    shape.degree(),
                    shape.gates
                );
                let mut pw = PartialWitness::new();
                for &t in &base.prover_only.public_inputs {
                    pw.set_target(t, F::ZERO)?;
                }
                let proof = base.prove(pw)?;
                base.verify(proof.clone())?;
                (base.verifier_only, proof)
            };
            let (builder, targets) = build_step(&shape, Some(&base_key));
            sizes.push(builder.num_gates());
            let data = builder.build::<Config>();
            ensure!(
                data.verifier_only != base_key,
                "inactive and active keys coincide"
            );
            ensure!(
                data.common == shape,
                "recursive geometry changed after pinning the empty verifier"
            );
            return Ok((
                Self {
                    data,
                    targets,
                    length: base.to_bytes().len(),
                    base,
                },
                sizes,
            ));
        }
        bail!("recursive circuit shape did not stabilize")
    }

    /// Exact padded circuit rows, including witness masking.
    pub fn rows(&self) -> usize {
        self.data.common.degree()
    }

    /// Fixed raw proof length, excluding transport and signatures.
    pub fn proof_bytes(&self) -> usize {
        self.length
    }

    /// Circuit digest for approval and pinning across processes.
    pub fn key_id(&self) -> [u8; 32] {
        crate::digest_bytes(self.data.verifier_only.circuit_digest)
    }

    pub(crate) fn verify(&self, p: &Proof) -> Result<Statement> {
        self.data.verify_cyclic(p.clone())?;
        Statement::parse(&p.public_inputs)
    }

    pub(crate) fn read(&self, bytes: &[u8]) -> Result<(Proof, Statement)> {
        let p = codec::decode(bytes, &self.data.common, &self.base)?;
        let statement = self.verify(&p)?;
        Ok((p, statement))
    }

    pub(crate) fn prove(
        &self,
        owner: &Opening,
        step: &Step,
        previous: Option<&Proof>,
        incoming: Option<&Proof>,
    ) -> Result<Proof> {
        ensure!(
            previous.is_some() == (step.op != BOOT) && incoming.is_some() == (step.op == RECEIVE),
            "wrong parent count"
        );
        let mut pw = PartialWitness::new();
        let t = &self.targets;
        t.step.set(&mut pw, owner, step)?;
        pw.set_verifier_data_target(&t.key, &self.data.verifier_only)?;
        pw.set_proof_with_pis_target(&t.own, previous.unwrap_or(&self.base))?;
        pw.set_proof_with_pis_target(&t.peer, incoming.unwrap_or(&self.base))?;
        let proof = self.data.prove(pw)?;
        self.verify(&proof)?;
        Ok(proof)
    }
}
