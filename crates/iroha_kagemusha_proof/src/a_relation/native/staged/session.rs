//! Proof production and source-bound restoration of one staged operation.

use std::sync::Arc;

use iroha_pasta::{CancellationToken, Ep, Eq, EqAffine, Fp, PastaCurve, msm::MemoryBudget};
use iroha_plonk::{
    DescriptorBinding, ProverConfig, ProverRandomness,
    keys::{SourceAdmissionSealV2, SourceBoundViewV2},
    work_metrics::{WorkPhase, WorkTimer},
};
use iroha_plonk_recursion::{
    AccumulatorT, FoldConfig, FoldInput, FoldPurpose, FoldTape, create_fold,
};

use super::{Continuation, Incoming, Plan, Prepared, Stage, StagedRelation};
use crate::{
    a_relation::{
        native::{
            Error,
            artifact::KeyArtifact,
            identity::{BoundV1, ProverInstanceV1},
            proving,
            support::{omega_instances, one_signal, verified_opening},
        },
        split::{SplitPlan, WCircuit, WKey},
    },
    omega::OmegaWitness,
    private_fold::{self, PrivateFoldBytes},
    q_sigma::native::IncomingMode,
};

/// Installed verifier metadata of every A and W stage, without proving buffers.
///
/// The installation owner authenticates the plan and the source catalog. Each proving
/// call borrows one admitted key, rebuilds that exact source and releases the proving
/// key before verification and decisions.
#[derive(Clone)]
pub struct Prover<R: StagedRelation> {
    pub(in crate::a_relation::native) plan: Plan<R>,
    pub(super) a: Vec<KeyArtifact<Eq>>,
    pub(super) w: Vec<KeyArtifact<Ep>>,
    pub(super) wrappers: Vec<WKey>,
    // Process-local instance identity; only this instance resumes its sessions.
    pub(super) identity: ProverInstanceV1,
}

fn bind<'a, C: PastaCurve>(
    keys: &'a [KeyArtifact<C>],
    stage: usize,
    seal: &'a SourceAdmissionSealV2<C>,
    cancellation: Option<&CancellationToken>,
) -> Result<SourceBoundViewV2<'a, C>, Error> {
    CancellationToken::checkpoint(cancellation)?;
    let artifact = keys.get(stage).ok_or(Error::Artifact)?;
    seal.bind(artifact.binding(), artifact.key(), cancellation)
        .map_err(Error::from)
}

fn require_installed<C: PastaCurve>(
    keys: &[KeyArtifact<C>],
    stage: usize,
    key: &SourceBoundViewV2<'_, C>,
) -> Result<(), Error> {
    keys.get(stage)
        .ok_or(Error::Artifact)?
        .require_source_bound(key)
        .map_err(|_| Error::Artifact)
}

impl<R: StagedRelation> Prover<R> {
    /// Bind an admitted seal to this exact installed A stage. This borrows existing
    /// metadata and retains no proving polynomials.
    ///
    /// # Errors
    /// Wrong stage, descriptor or verifier identity, or cancellation.
    pub fn bind_a<'a>(
        &'a self,
        stage: usize,
        seal: &'a SourceAdmissionSealV2<Eq>,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceBoundViewV2<'a, Eq>, Error> {
        bind(&self.a, stage, seal, cancellation)
    }

    /// Bind an admitted seal to this exact installed W stage. This borrows existing
    /// metadata and retains no proving polynomials.
    ///
    /// # Errors
    /// Wrong stage, descriptor or verifier identity, or cancellation.
    pub fn bind_w<'a>(
        &'a self,
        stage: usize,
        seal: &'a SourceAdmissionSealV2<Ep>,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceBoundViewV2<'a, Ep>, Error> {
        bind(&self.w, stage, seal, cancellation)
    }

    /// Verify every hard original and open a session over the installed artifacts.
    ///
    /// # Errors
    /// A wrong original shape or any failed proof or complete decision.
    pub fn prepare(&self, input: R::Inputs, budget: MemoryBudget) -> Result<Session<'_, R>, Error> {
        self.prepare_cancellable(input, budget, None)
    }

    /// [`Self::prepare`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::prepare`], or cancellation without a partial verdict.
    pub fn prepare_cancellable(
        &self,
        input: R::Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Session<'_, R>, Error> {
        Ok(Session {
            prover: self,
            prepared: self.plan.prepare_cancellable(input, budget, cancellation)?,
        })
    }

    /// Resume a session retained from this exact prover instance.
    ///
    /// Nothing is read or verified again: `prepare` on this instance verified the
    /// retained preparation. Checkpoints that session produced or restored stay bound to
    /// the same preparation; every later durable entry must still be restored strictly
    /// from its bytes.
    ///
    /// # Errors
    /// [`Error::Input`] when another prover instance retained the state, including an
    /// identically installed one; the state is dropped.
    pub fn resume(&self, retained: RetainedSession<R>) -> Result<Session<'_, R>, Error> {
        let prepared = self.identity.admit(retained.0).map_err(|_| Error::Input)?;
        Ok(Session {
            prover: self,
            prepared,
        })
    }

    /// Installed descriptors in alternating A/W checkpoint order.
    #[must_use]
    pub fn descriptors(&self) -> Vec<&DescriptorBinding> {
        let mut out = Vec::with_capacity(self.a.len() + self.w.len());
        for (stage, a) in self.a.iter().enumerate() {
            out.push(a.binding());
            out.extend(self.w.get(stage).map(KeyArtifact::binding));
        }
        out
    }
}

/// Source-bound proving session over fixed installed artifacts.
pub struct Session<'a, R: StagedRelation> {
    pub(super) prover: &'a Prover<R>,
    pub(super) prepared: Arc<Prepared<R>>,
}

/// A session's verified preparation, detached between fold calls.
///
/// Only [`Session::into_retained`] creates one, and only [`Prover::resume`] on the
/// prover instance that prepared it consumes it. It is move-only, process-local and
/// never serialized or built from bytes. It keeps the preparation that the session's
/// checkpoints share, but no proving key, original-store handle or durable checkpoint.
pub struct RetainedSession<R: StagedRelation>(BoundV1<Arc<Prepared<R>>>);

impl<R: StagedRelation> Session<'_, R> {
    /// Detach this session's verified preparation so a later fold call can resume it on
    /// the same prover instance instead of preparing again. Checkpoints this session
    /// produced or restored remain usable by the resumed session.
    #[must_use]
    pub fn into_retained(self) -> RetainedSession<R> {
        RetainedSession(self.prover.identity.bind(self.prepared))
    }

    /// Refuse a checkpoint of any other preparation, then verify its proof and decide
    /// every claim it carries.
    pub(super) fn verify_a(
        &self,
        source: &ACheckpoint<R>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<(), Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.require_source(source)?;
        let plan = &self.prepared.plan;
        let key = self.prover.a.get(source.stage()).ok_or(Error::Artifact)?;
        iroha_plonk::verifier::verify_full_cancellable(
            &plan.vesta,
            key.binding(),
            key.key(),
            std::slice::from_ref(&source.public),
            &source.proof,
            budget,
            cancellation,
        )?;
        let circuit = &source.circuit;
        circuit
            .pallas
            .decide_cancellable(&plan.pallas, budget, cancellation)?;
        circuit
            .part()
            .decide_cancellable(&plan.vesta, budget, cancellation)?;
        source
            .opening
            .decide_cancellable(&plan.vesta, budget, cancellation)
            .map_err(Error::from)
    }

    pub(super) fn require_source(&self, source: &ACheckpoint<R>) -> Result<(), Error> {
        if Arc::ptr_eq(&source.circuit.source, &self.prepared) {
            Ok(())
        } else {
            Err(Error::Input)
        }
    }

    /// Verify one A proof against its rederived frame. This alone creates A checkpoints.
    fn checked_a(
        &self,
        circuit: Stage<R>,
        proof: Vec<u8>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        let public = circuit.public()?;
        let key = self.prover.a.get(circuit.index()).ok_or(Error::Artifact)?;
        let opening = verified_opening(
            &self.prepared.plan.vesta,
            key.binding(),
            key.key(),
            std::slice::from_ref(&public),
            &proof,
            budget,
            cancellation,
        )?;
        let checkpoint = ACheckpoint {
            circuit,
            public,
            proof,
            opening,
        };
        if R::RECHECKS_A {
            self.verify_a(&checkpoint, budget, cancellation)?;
        }
        Ok(checkpoint)
    }

    /// Prove one assembled A stage. The caller has matched `key` to the stage.
    fn prove_a(
        &self,
        circuit: Stage<R>,
        key: &SourceBoundViewV2<'_, Eq>,
        randomness: ProverRandomness,
        config: ProverConfig,
        budget: MemoryBudget,
    ) -> Result<ACheckpoint<R>, Error> {
        let public = circuit.public()?;
        let output = proving::prove(
            &self.prepared.plan.vesta,
            key,
            &circuit,
            &[public],
            randomness,
            config,
        )?;
        let _self_verification = WorkTimer::start(WorkPhase::SelfVerify);
        self.checked_a(circuit, output.proof, budget, config.cancellation)
    }

    /// Prove A1 with the hard predecessor's fold.
    ///
    /// # Errors
    /// A key of another stage, a failed fold, proof or complete decision.
    pub fn first(
        &self,
        key: &SourceBoundViewV2<'_, Eq>,
        tape: FoldTape<Ep>,
        fold: &FoldConfig,
        randomness: ProverRandomness,
        config: ProverConfig,
    ) -> Result<ACheckpoint<R>, Error> {
        let (fold, config) = one_signal(fold, config);
        require_installed(&self.prover.a, 0, key)?;
        let circuit = self.prepared.first(tape, &fold)?;
        self.prove_a(circuit, key, randomness, config, fold.kernel_budget)
    }

    /// Restore A1 from its proof and carried Pallas claim. The expected frame comes from
    /// this session's originals.
    ///
    /// # Errors
    /// A noncanonical or different claim, a changed source, or a failed proof or decision.
    pub fn restore_first(
        &self,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint<R>, Error> {
        self.restore_first_cancellable(proof, pallas, budget, None)
    }

    pub(super) fn restore_first_cancellable(
        &self,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.restore_stage(None, proof, pallas, budget, cancellation)
    }

    /// Decode the carried claim, rebuild the stage around it and verify its proof.
    fn restore_stage(
        &self,
        continuation: Option<Continuation>,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        let pallas = AccumulatorT::<Ep>::from_bytes(pallas).map_err(|_| Error::Input)?;
        if !R::RECHECKS_A {
            pallas.decide_cancellable(&self.prepared.plan.pallas, budget, cancellation)?;
        }
        let circuit = Stage {
            source: Arc::clone(&self.prepared),
            continuation,
            pallas,
            fold: PrivateFoldBytes::unknown(),
            known: true,
        };
        self.checked_a(circuit, proof, budget, cancellation)
    }

    /// Prove the fixed W continuation of a nonterminal A checkpoint. Its Vesta slots are
    /// the source part, the actual A opening and two explicit trivial claims.
    ///
    /// # Errors
    /// A terminal or foreign checkpoint, a key of another stage, or a failed proof.
    pub fn wrapper(
        &self,
        key: &SourceBoundViewV2<'_, Ep>,
        source: &ACheckpoint<R>,
        tape: FoldTape<Eq>,
        fold: &FoldConfig,
        randomness: ProverRandomness,
        config: ProverConfig,
    ) -> Result<WCheckpoint<R>, Error> {
        let (fold, config) = one_signal(fold, config);
        let stage = source.stage();
        // No W is installed after the terminal A.
        require_installed(&self.prover.w, stage, key)?;
        self.verify_a(source, fold.kernel_budget, config.cancellation)?;
        let plan = &self.prepared.plan;
        let a = self.prover.a.get(stage).ok_or(Error::Artifact)?;
        let (vfold, vesta) = private_fold::wrapper(
            &plan.vesta,
            a.binding(),
            a.key(),
            std::slice::from_ref(&source.public),
            &source.proof,
            tape,
            &fold,
        )?;
        vesta.decide_cancellable(&plan.vesta, fold.kernel_budget, config.cancellation)?;
        let allowed = a
            .key()
            .kagemusha_digest(a.binding())
            .map_err(|_| Error::Artifact)?;
        let circuit = WCircuit::new(
            plan.context(),
            stage,
            a.binding().clone(),
            plan.vesta.clone(),
            vec![allowed],
            OmegaWitness {
                key: a.key().clone(),
                instances: source.public.clone(),
                proof: source.proof.clone(),
                length: u32::try_from(source.proof.len()).map_err(|_| Error::Input)?,
                fold: PrivateFoldBytes::from_fold(vfold),
            },
        )
        .map_err(|_| Error::Input)?;
        let public = omega_instances(source.public[0], &vesta)?;
        let output = proving::prove(&plan.pallas, key, &circuit, &public, randomness, config)?;
        let _self_verification = WorkTimer::start(WorkPhase::SelfVerify);
        self.restore_wrapper_cancellable(
            source,
            output.proof,
            &vesta.to_bytes(),
            fold.kernel_budget,
            config.cancellation,
        )
    }

    /// Restore a W proof and its Vesta claim for the exact preceding A checkpoint.
    ///
    /// # Errors
    /// A terminal or foreign checkpoint, a noncanonical claim, or a failed proof or
    /// decision.
    pub fn restore_wrapper(
        &self,
        source: &ACheckpoint<R>,
        proof: Vec<u8>,
        vesta: &[u8],
        budget: MemoryBudget,
    ) -> Result<WCheckpoint<R>, Error> {
        self.restore_wrapper_cancellable(source, proof, vesta, budget, None)
    }

    pub(super) fn restore_wrapper_cancellable(
        &self,
        source: &ACheckpoint<R>,
        proof: Vec<u8>,
        vesta: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<WCheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.verify_a(source, budget, cancellation)?;
        let key = self.prover.w.get(source.stage()).ok_or(Error::Input)?;
        let plan = &self.prepared.plan;
        let vesta = AccumulatorT::<Eq>::from_bytes(vesta).map_err(|_| Error::Input)?;
        vesta.decide_cancellable(&plan.vesta, budget, cancellation)?;
        let opening = verified_opening(
            &plan.pallas,
            key.binding(),
            key.key(),
            &omega_instances(source.public[0], &vesta)?,
            &proof,
            budget,
            cancellation,
        )?;
        Ok(WCheckpoint {
            source: source.clone(),
            proof,
            vesta,
            opening,
        })
    }

    /// Verify a W checkpoint again before anything is built on it.
    pub(super) fn verified_wrapper(
        &self,
        wrapper: &WCheckpoint<R>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<WCheckpoint<R>, Error> {
        self.restore_wrapper_cancellable(
            &wrapper.source,
            wrapper.proof.clone(),
            &wrapper.vesta.to_bytes(),
            budget,
            cancellation,
        )
    }

    /// Resume the A stage that follows a verified W under its installed wrapper key.
    fn continuation(&self, wrapper: WCheckpoint<R>) -> Result<Continuation, Error> {
        let previous = wrapper.source.stage();
        let plan = &self.prepared.plan;
        let split = SplitPlan::new(
            plan.context().clone(),
            previous + 1,
            self.prover
                .wrappers
                .get(previous)
                .ok_or(Error::Artifact)?
                .clone(),
            &plan.pallas,
        )
        .map_err(|_| Error::Artifact)?;
        Ok(Continuation {
            plan: split,
            proof: wrapper.proof,
            carried: wrapper.source.circuit.pallas,
            vesta: wrapper.vesta,
        })
    }

    /// Fold every Pallas obligation of the next A stage. The ordered slots are the
    /// carried claim, the actual W opening, the terminal's selected incoming claims and
    /// that stage's actual Q openings.
    fn next_stage(
        &self,
        wrapper: &WCheckpoint<R>,
        tape: FoldTape<Ep>,
        fold: &FoldConfig,
    ) -> Result<Stage<R>, Error> {
        let cancellation = fold.cancellation.as_ref();
        let wrapper = self.verified_wrapper(wrapper, fold.kernel_budget, cancellation)?;
        let source = &self.prepared;
        let (context, params) = (source.plan.context(), &source.plan.pallas);
        let next = wrapper.source.stage() + 1;
        let terminal = next + 1 == context.stage_count();
        let mut claims = vec![
            wrapper.source.circuit.pallas.as_input(),
            wrapper.opening.clone(),
        ];
        if terminal {
            claims.extend(source.selected.iter().cloned());
        }
        for index in context.q_partition(next).ok_or(Error::Artifact)? {
            claims.push(source.q_openings[*index].clone());
        }
        let purpose = if terminal {
            private_fold::terminal_inputs(params, &mut claims, fold)?
        } else {
            FoldPurpose::AContinuation
        };
        let (proof, pallas) = create_fold(params, &claims, tape, purpose, fold)?;
        pallas.decide_cancellable(params, fold.kernel_budget, cancellation)?;
        Ok(Stage {
            source: Arc::clone(source),
            continuation: Some(self.continuation(wrapper)?),
            pallas,
            fold: PrivateFoldBytes::from_fold(proof),
            known: true,
        })
    }

    /// Build the next A relation and its public frame from a checked W, for artifact
    /// tooling. No unverified source is accepted.
    ///
    /// # Errors
    /// A foreign checkpoint, a failed proof or an undecidable fold.
    pub fn next_circuit(
        &self,
        wrapper: &WCheckpoint<R>,
        tape: FoldTape<Ep>,
        fold: &FoldConfig,
    ) -> Result<(Stage<R>, Vec<Fp>), Error> {
        let stage = self.next_stage(wrapper, tape, fold)?;
        let public = stage.public()?;
        Ok((stage, public))
    }

    /// Prove the A stage that follows a checked W.
    ///
    /// # Errors
    /// A foreign checkpoint, a key of another stage, or a failed fold, proof or decision.
    pub fn advance(
        &self,
        key: &SourceBoundViewV2<'_, Eq>,
        wrapper: &WCheckpoint<R>,
        tape: FoldTape<Ep>,
        fold: &FoldConfig,
        randomness: ProverRandomness,
        config: ProverConfig,
    ) -> Result<ACheckpoint<R>, Error> {
        let (fold, config) = one_signal(fold, config);
        require_installed(&self.prover.a, wrapper.stage() + 1, key)?;
        let circuit = self.next_stage(wrapper, tape, &fold)?;
        self.prove_a(circuit, key, randomness, config, fold.kernel_budget)
    }

    /// Restore a later A stage from its checked W and carried Pallas claim.
    ///
    /// # Errors
    /// A foreign checkpoint, a noncanonical or different claim, or a failed proof or
    /// decision.
    pub fn restore_a(
        &self,
        wrapper: &WCheckpoint<R>,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint<R>, Error> {
        self.restore_a_cancellable(wrapper, proof, pallas, budget, None)
    }

    pub(super) fn restore_a_cancellable(
        &self,
        wrapper: &WCheckpoint<R>,
        proof: Vec<u8>,
        pallas: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let wrapper = self.verified_wrapper(wrapper, budget, cancellation)?;
        let continuation = self.continuation(wrapper)?;
        self.restore_stage(Some(continuation), proof, pallas, budget, cancellation)
    }

    /// Verify the terminal A again and export every obligation the final Omega consumes.
    /// This grants no monetary completion: Omega must still be proved and made durable.
    ///
    /// # Errors
    /// A nonterminal or foreign checkpoint, or a failed proof or decision.
    pub fn terminal(
        &self,
        source: &ACheckpoint<R>,
        budget: MemoryBudget,
    ) -> Result<Terminal, Error> {
        self.terminal_cancellable(source, budget, None)
    }

    /// [`Self::terminal`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::terminal`], or cancellation without a partial verdict.
    pub fn terminal_cancellable(
        &self,
        source: &ACheckpoint<R>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Terminal, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.verify_a(source, budget, cancellation)?;
        let continuation = source
            .circuit
            .continuation
            .as_ref()
            .filter(|continuation| continuation.plan.is_terminal())
            .ok_or(Error::Input)?;
        let Incoming {
            vesta,
            mode,
            correction,
        } = R::incoming(&self.prepared, budget, cancellation)?;
        Ok(Terminal {
            proof: source.proof.clone(),
            instances: source.public.clone(),
            pallas: source.circuit.pallas.clone(),
            vesta_part: continuation.vesta.clone(),
            predecessor_vesta: self.prepared.predecessor.vesta.clone(),
            incoming_vesta: vesta,
            incoming_mode: mode,
            incoming_correction: correction,
            opening: source.opening.clone(),
        })
    }
}

/// Fully verified A checkpoint. Its ordinal, context and claims are private.
#[derive(Clone)]
pub struct ACheckpoint<R: StagedRelation> {
    pub(super) circuit: Stage<R>,
    pub(super) public: Vec<Fp>,
    pub(super) proof: Vec<u8>,
    pub(super) opening: FoldInput<Eq>,
}

impl<R: StagedRelation> ACheckpoint<R> {
    /// Zero-based A ordinal, fixed by the continuation chain.
    #[must_use]
    pub fn stage(&self) -> usize {
        self.circuit.index()
    }

    /// Exact original proof for immutable custody.
    #[must_use]
    pub fn proof(&self) -> &[u8] {
        &self.proof
    }

    /// Exact 69-word public frame.
    #[must_use]
    pub fn instances(&self) -> &[Fp] {
        &self.public
    }

    /// Canonical carried Pallas claim, for restoration.
    #[must_use]
    pub fn pallas_bytes(&self) -> [u8; 544] {
        self.circuit.pallas.to_bytes()
    }
}

/// Fully verified W checkpoint coupled to its exact source A.
#[derive(Clone)]
pub struct WCheckpoint<R: StagedRelation> {
    pub(super) source: ACheckpoint<R>,
    pub(super) proof: Vec<u8>,
    pub(super) vesta: AccumulatorT<Eq>,
    pub(super) opening: FoldInput<Ep>,
}

impl<R: StagedRelation> WCheckpoint<R> {
    /// Zero-based W ordinal, equal to its source A's.
    #[must_use]
    pub fn stage(&self) -> usize {
        self.source.stage()
    }

    /// Exact original W proof for immutable custody.
    #[must_use]
    pub fn proof(&self) -> &[u8] {
        &self.proof
    }

    /// Canonical deciding Vesta claim, for restoration.
    #[must_use]
    pub fn vesta_bytes(&self) -> [u8; 544] {
        self.vesta.to_bytes()
    }
}

/// The terminal A proof and every distinct obligation the final Omega consumes.
#[derive(Clone, Debug)]
pub struct Terminal {
    /// Original terminal A proof under its installed key.
    pub proof: Vec<u8>,
    /// Exact 69-word public frame.
    pub instances: Vec<Fp>,
    /// Accumulated Pallas claim, including any selected incoming claims once.
    pub pallas: AccumulatorT<Ep>,
    /// Vesta part carried by the last W.
    pub vesta_part: AccumulatorT<Eq>,
    /// Hard predecessor's Vesta claim, distinct from the part and the opening.
    pub predecessor_vesta: AccumulatorT<Eq>,
    /// Original incoming Vesta claim; Omega performs its committed mode selection.
    pub incoming_vesta: AccumulatorT<Eq>,
    /// Incoming mode committed in the frame.
    pub incoming_mode: IncomingMode,
    /// Correction point committed in the frame.
    pub incoming_correction: EqAffine,
    /// The terminal A's own opening.
    pub opening: FoldInput<Eq>,
}
