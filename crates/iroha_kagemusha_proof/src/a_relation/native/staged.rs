//! The proof chain shared by every multi-stage family.
//!
//! Send, Refresh, Receive and Archive each prove several A stages joined by W
//! continuations. They differ only in the originals they check, the relation a stage
//! constrains and the incoming obligation their terminal exports: a [`StagedRelation`]
//! supplies exactly those. Installation and original-key import (`original`), proving
//! and restoration (`session`) and the durable checkpoint entry points (`checkpoint`)
//! have one owner here.
//!
//! A produced or restored checkpoint is released only after its complete native proof
//! and every claim it carries verify, and it stays bound to the shared preparation it
//! came from.

use core::fmt::Debug;
use std::sync::Arc;

use ff::PrimeField;
use iroha_pasta::{
    CancellationToken, Ep, Eq, EqAffine, Fp, Fq, msm::MemoryBudget, poseidon::hash_with_domain,
};
use iroha_plonk::{
    VerifyingKey,
    cs::ConstraintSystem,
    frontend::{Circuit, Error as LayoutError, Layouter, Region, SimpleFloorPlanner},
    pcs::ipa::PinnedParams,
};
use iroha_plonk_gadgets::{Word, bytes::tape::BytesChip, statement::foreign_limbs};
use iroha_plonk_recursion::{
    AccumulatorT, FoldConfig, FoldInput, FoldPurpose, FoldTape, create_fold, verifier::VerifierChip,
};

use super::{
    Error,
    cells::{Cells, StageConfig},
    support::{
        internal_public, mode_words, omega_instances, push_pallas, stage_digest, terminal_digest,
        trivial_vesta_claim, verified_opening, vesta_words,
    },
};
use crate::{
    a_relation::{
        IncomingVestaCells, LINEAGE_FIELDS, PredecessorCells, ProofMessageCells,
        SelectedPallasCells, SigmaBindingCells, VerifiedQCells,
        context::{CONTEXT_DOMAIN, ContextInputs, ContextPlan},
        split::{ResumedContextCells, SplitPlan, close_first, close_stage, resume_context},
        verify_predecessor,
    },
    admin_sigma::StateWitness,
    omega::OmegaPlan,
    private_fold::PrivateFoldBytes,
    q_sigma::native::IncomingMode,
};

mod checkpoint;
mod original;
mod session;

pub use session::{ACheckpoint, Prover, RetainedSession, Session, Terminal, WCheckpoint};

/// Every terminal A uses the tagged-three layout of the common Omega catalog.
pub const TERMINAL_RANGE_BUSES: usize = 3;

/// Original Q proof and its exact descriptor-shaped public columns.
#[derive(Clone, Debug)]
pub struct QInput {
    /// Descriptor-sized unframed proof bytes.
    pub proof: Vec<u8>,
    /// Exact public columns, including every soft verdict; never an acceptance verdict.
    pub instances: Vec<Vec<Fq>>,
}

/// Original predecessor Omega proof and both accumulator claims it transports.
#[derive(Clone, Debug)]
pub struct PredecessorInput {
    /// Descriptor-sized unframed proof under the installed common Omega key.
    pub proof: Vec<u8>,
    /// Canonical Pallas claim bytes.
    pub pallas: [u8; 544],
    /// Canonical Vesta claim bytes.
    pub vesta: [u8; 544],
}

/// The predecessor Omega after its proof and both transported claims verified.
#[derive(Clone, Debug)]
pub struct Predecessor {
    pub(super) proof: Vec<u8>,
    pub(super) pallas: AccumulatorT<Ep>,
    pub(super) vesta: AccumulatorT<Eq>,
    pub(super) opening: FoldInput<Ep>,
}

/// The incoming Vesta obligation a terminal A exports beside its own claims.
#[derive(Clone, Debug)]
pub struct Incoming {
    pub(super) vesta: AccumulatorT<Eq>,
    pub(super) mode: IncomingMode,
    pub(super) correction: EqAffine,
}

/// What one family adds to the shared chain: its installed owners, its checked
/// originals and the relation each stage constrains.
pub trait StagedRelation: Clone + Debug {
    /// Frame identity that keeps one family's checkpoints out of every other family.
    const FRAME: &'static str;
    /// Every A stage count this family's compiled schedules can have.
    const A_STAGES: &'static [usize];
    /// Range buses of every A stage before the terminal.
    const INTERNAL_RANGE_BUSES: usize;
    /// Whether a stage assigns its proofs through the shared byte tape, or as whole
    /// 32-byte messages. Like the bus count, this is part of every installed key.
    const TAPED_PROOFS: bool;
    /// Where a restored A decides its carried Pallas claim. Receive and Archive verify
    /// every produced or restored checkpoint once more as a whole, which decides that
    /// claim last; Send and Refresh decide it before they read the proof.
    const RECHECKS_A: bool;

    /// Originals of one operation, as its caller supplies them.
    type Inputs;
    /// Checked originals the circuit assigns besides the Q and predecessor proofs.
    type Originals;

    /// Installed operation, object schema and stage schedule.
    fn context(&self) -> &ContextPlan;

    /// Verify every hard proof and claim of `input` and keep what the stages assign.
    /// Soft evidence stays a proposal for its circuit owner.
    ///
    /// # Errors
    /// A wrong original shape, a failed proof or decision, or cancellation.
    fn prepare(
        plan: &Plan<Self>,
        input: Self::Inputs,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Prepared<Self>, Error>;

    /// Placeholder originals with the plan's exact tape sizes. They reconstruct a
    /// witnessless source and are never decided or proved.
    ///
    /// # Errors
    /// A plan without one of this family's fixed owners.
    fn blank(plan: &Plan<Self>) -> Result<Self::Originals, Error>;

    /// Predecessor and successor state of the operation.
    fn states(originals: &Self::Originals) -> [&StateWitness; 2];

    /// Words of the complete context that every stage commits to, in schema order.
    ///
    /// # Errors
    /// An original outside its fixed encoding.
    fn context_words(source: &Prepared<Self>) -> Result<Vec<Fp>, Error>;

    /// Incoming obligation of the terminal frame: the pinned trivial claim unless the
    /// family verifies an incoming lineage.
    ///
    /// # Errors
    /// An unusable claim, or cancellation.
    fn incoming(
        _: &Prepared<Self>,
        _: MemoryBudget,
        _: Option<&CancellationToken>,
    ) -> Result<Incoming, Error> {
        let claim = trivial_vesta_claim()?;
        Ok(Incoming {
            vesta: AccumulatorT::new(*claim.g(), *claim.challenges())
                .map_err(|_| Error::Artifact)?,
            mode: IncomingMode::Trivial,
            correction: *claim.g(),
        })
    }

    /// Assign and constrain one complete stage. The assignment order is part of every
    /// installed verifying key.
    ///
    /// # Errors
    /// A missing owner or a failed assignment.
    fn synthesize(
        stage: &Stage<Self>,
        config: StageConfig,
        layouter: impl Layouter<Fp>,
    ) -> Result<(), LayoutError>;
}

/// Immutable circuit metadata of one installed operation.
#[derive(Clone, Debug)]
pub struct Plan<R: StagedRelation> {
    pub(super) relation: R,
    pub(in crate::a_relation) predecessor_key: VerifyingKey<Ep>,
    pub(in crate::a_relation) pallas: PinnedParams<Ep>,
    pub(in crate::a_relation) vesta: PinnedParams<Eq>,
}

impl<R: StagedRelation> Plan<R> {
    /// Couple a family's checked schedule to its common Omega key and parameters.
    pub(super) fn installed(
        relation: R,
        predecessor_key: VerifyingKey<Ep>,
        pallas: PinnedParams<Ep>,
        vesta: PinnedParams<Eq>,
    ) -> Result<Self, Error> {
        pallas.require_k(16).map_err(|_| Error::Artifact)?;
        vesta.require_k(16).map_err(|_| Error::Artifact)?;
        let binding = relation
            .context()
            .operation()
            .omega()
            .ok_or(Error::Artifact)?
            .binding();
        let descriptor = binding.descriptor();
        if predecessor_key.descriptor_digest() != binding.digest()
            || descriptor.k != 16
            || descriptor.instance_lengths != [1, 2, 16]
            || descriptor.instance_types.as_deref() != Some(&OmegaPlan::instance_types())
        {
            return Err(Error::Artifact);
        }
        predecessor_key
            .kagemusha_digest(binding)
            .map_err(|_| Error::Artifact)?;
        Ok(Self {
            relation,
            predecessor_key,
            pallas,
            vesta,
        })
    }

    /// Complete fixed context schema, stage schedule and Q assignment.
    pub fn context(&self) -> &ContextPlan {
        self.relation.context()
    }

    /// Verify every hard original and keep what the stage circuits assign.
    ///
    /// # Errors
    /// A wrong original shape or any failed proof or complete decision.
    pub fn prepare(
        &self,
        input: R::Inputs,
        budget: MemoryBudget,
    ) -> Result<Arc<Prepared<R>>, Error> {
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
    ) -> Result<Arc<Prepared<R>>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        R::prepare(self, input, budget, cancellation).map(Arc::new)
    }

    /// Verify the predecessor Omega under the installed key and `lineage`, and decide
    /// both claims it transports.
    pub(super) fn verify_predecessor(
        &self,
        input: PredecessorInput,
        lineage: &[Fp; LINEAGE_FIELDS],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Predecessor, Error> {
        let pallas = AccumulatorT::<Ep>::from_bytes(&input.pallas).map_err(|_| Error::Input)?;
        let vesta = AccumulatorT::<Eq>::from_bytes(&input.vesta).map_err(|_| Error::Input)?;
        pallas.decide_cancellable(&self.pallas, budget, cancellation)?;
        vesta.decide_cancellable(&self.vesta, budget, cancellation)?;
        let binding = self
            .context()
            .operation()
            .omega()
            .ok_or(Error::Artifact)?
            .binding();
        let key = self
            .predecessor_key
            .kagemusha_digest(binding)
            .map_err(|_| Error::Artifact)?;
        if lineage[LINEAGE_FIELDS - 1] != key {
            return Err(Error::Input);
        }
        let opening = verified_opening(
            &self.pallas,
            binding,
            &self.predecessor_key,
            &omega_instances(terminal_digest(lineage, &pallas.as_input())?, &vesta)?,
            &input.proof,
            budget,
            cancellation,
        )?;
        Ok(Predecessor {
            proof: input.proof,
            pallas,
            vesta,
            opening,
        })
    }

    /// Verify every installed Q proof and return its decided opening, in plan order.
    pub(super) fn verify_q(
        &self,
        q: &[QInput],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Vec<FoldInput<Ep>>, Error> {
        let operation = self.context().operation();
        if q.len() != operation.q_count() {
            return Err(Error::Input);
        }
        q.iter()
            .enumerate()
            .map(|(index, source)| {
                let fixed = operation.q(index).ok_or(Error::Artifact)?;
                verified_opening(
                    fixed.verifier().params(),
                    fixed.verifier().binding(),
                    &fixed.key,
                    &source.instances,
                    &source.proof,
                    budget,
                    cancellation,
                )
            })
            .collect()
    }
}

/// Checked originals of one operation, shared by all of its stages and checkpoints.
/// Nothing here certifies soft evidence or authorizes a wallet commit.
pub struct Prepared<R: StagedRelation> {
    pub(super) plan: Plan<R>,
    pub(super) originals: R::Originals,
    pub(super) predecessor: Predecessor,
    pub(super) q: Vec<QInput>,
    pub(super) q_openings: Vec<FoldInput<Ep>>,
    /// Deciding Vesta part that the first W folds.
    pub(super) part: FoldInput<Eq>,
    /// Selected incoming Pallas obligations that the terminal A folds, in slot order.
    pub(super) selected: Vec<FoldInput<Ep>>,
}

impl<R: StagedRelation> Prepared<R> {
    /// Digest of the complete context, the source identity of every checkpoint.
    fn context_digest(&self) -> Result<Fp, Error> {
        Ok(hash_with_domain(
            u64::from_le_bytes(CONTEXT_DOMAIN),
            &R::context_words(self)?,
        ))
    }

    /// The words every family's context starts with: the fixed schema, the operation's
    /// statements, both states and both claims of the predecessor.
    pub(super) fn transition_words(&self, statements: &[&[Fp]]) -> Result<Vec<Fp>, Error> {
        let [before, after] = R::states(&self.originals);
        let mut words = self.plan.context().schema().to_vec();
        for statement in statements {
            words.extend_from_slice(statement);
        }
        words.extend(before.core);
        words.extend(before.rest);
        words.extend(before.lineage);
        push_pallas(&mut words, &self.predecessor.pallas.as_input())?;
        words.extend(vesta_words(&self.predecessor.vesta.as_input()));
        words.extend(after.core);
        words.extend(after.rest);
        words.extend(after.lineage);
        Ok(words)
    }

    /// Every public Q scalar as its two foreign limbs, in plan order.
    pub(super) fn q_limbs(&self) -> impl Iterator<Item = Fp> + '_ {
        self.q
            .iter()
            .flat_map(|q| q.instances.iter().flatten())
            .flat_map(|value| foreign_limbs(value).map(Fp::from_u128))
    }

    /// Fold the predecessor's carried claim and opening into the first stage.
    fn first(self: &Arc<Self>, tape: FoldTape<Ep>, config: &FoldConfig) -> Result<Stage<R>, Error> {
        let (fold, pallas) = create_fold(
            &self.plan.pallas,
            &[
                self.predecessor.pallas.as_input(),
                self.predecessor.opening.clone(),
            ],
            tape,
            FoldPurpose::AInitial,
            config,
        )?;
        pallas.decide_cancellable(
            &self.plan.pallas,
            config.kernel_budget,
            config.cancellation.as_ref(),
        )?;
        Ok(Stage {
            source: Arc::clone(self),
            continuation: None,
            pallas,
            fold: PrivateFoldBytes::from_fold(fold),
            known: true,
        })
    }

    /// Build the actual A1 relation and its exact public frame.
    /// The tape randomizes a real fold; it chooses no profile or obligation.
    ///
    /// # Errors
    /// A failed predecessor fold or complete decision.
    pub fn first_circuit(
        self: &Arc<Self>,
        tape: FoldTape<Ep>,
        config: &FoldConfig,
    ) -> Result<(Stage<R>, Vec<Fp>), Error> {
        let stage = self.first(tape, config)?;
        let public = stage.public()?;
        Ok((stage, public))
    }
}

/// The verified W proof that one A stage resumes, and the claims carried across it.
#[derive(Clone)]
pub struct Continuation {
    pub(super) plan: SplitPlan,
    pub(super) proof: Vec<u8>,
    pub(super) carried: AccumulatorT<Ep>,
    pub(super) vesta: AccumulatorT<Eq>,
}

/// One installed A stage circuit. Checkpoint order alone selects the stage.
#[derive(Clone)]
pub struct Stage<R: StagedRelation> {
    pub(super) source: Arc<Prepared<R>>,
    pub(super) continuation: Option<Continuation>,
    pub(super) pallas: AccumulatorT<Ep>,
    pub(super) fold: PrivateFoldBytes,
    /// Whether the witnesses are known; key generation lays out the same relation without.
    pub(super) known: bool,
}

impl<R: StagedRelation> Stage<R> {
    /// Zero-based ordinal in the installed schedule.
    pub(super) fn index(&self) -> usize {
        self.continuation.as_ref().map_or(0, |c| c.plan.stage())
    }

    pub(super) const fn cells(&self) -> Cells {
        Cells { known: self.known }
    }

    pub(super) fn is_terminal(&self) -> bool {
        self.continuation
            .as_ref()
            .is_some_and(|c| c.plan.is_terminal())
    }

    /// The Vesta part that this stage's successor folds.
    fn part(&self) -> FoldInput<Eq> {
        self.continuation
            .as_ref()
            .map_or_else(|| self.source.part.clone(), |c| c.vesta.as_input())
    }

    /// The exact 69-word public frame, derived from the retained originals.
    fn public(&self) -> Result<Vec<Fp>, Error> {
        let source = &self.source;
        if !self.is_terminal() {
            let digest = stage_digest(
                source.plan.context(),
                self.index(),
                source.context_digest()?,
                &self.pallas,
            )?;
            return internal_public(digest, &self.part());
        }
        let incoming = R::incoming(source, MemoryBudget::DEFAULT, None)?;
        let part = self.part();
        let mut words = vec![
            terminal_digest(
                &R::states(&source.originals)[1].lineage,
                &self.pallas.as_input(),
            )?,
            Fp::from(u64::from(part.source_k())),
        ];
        words.extend(vesta_words(&part));
        words.extend(vesta_words(&source.predecessor.vesta.as_input()));
        words.extend(vesta_words(&incoming.vesta.as_input()));
        words.extend(mode_words(incoming.mode));
        let (x, y) = iroha_plonk::transcript::generator_coordinates::<Eq>(&incoming.correction);
        for coordinate in [x, y] {
            words.extend(foreign_limbs(&coordinate).map(Fp::from_u128));
        }
        if words.len() != 69 {
            return Err(Error::Input);
        }
        Ok(words)
    }
}

/// What one stage verified before its own relation.
pub(super) enum Opened {
    /// A1 verified the hard predecessor Omega.
    First(PredecessorCells),
    /// A later stage verified the W that carries the preceding A.
    Resumed(ResumedContextCells),
}

impl<R: StagedRelation> Stage<R> {
    /// Assign one proof in the form this family's keys fix.
    pub(super) fn proof(
        &self,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        proof: &[u8],
    ) -> Result<ProofMessageCells, LayoutError> {
        if R::TAPED_PROOFS {
            self.cells().carrier(chip, bytes, region, proof)
        } else {
            self.cells().proof(chip, region, proof)
        }
    }

    /// Verify the predecessor Omega in A1, or the preceding W in every later stage.
    pub(super) fn open(
        &self,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        input: &ContextInputs<'_>,
        sigma: &[SigmaBindingCells],
    ) -> Result<Opened, LayoutError> {
        let cells = self.cells();
        if let Some(resume) = &self.continuation {
            let pallas = cells.pallas(chip, region, Some(&resume.carried.as_input()))?;
            let vesta = cells.vesta(chip, region, Some(&resume.vesta))?;
            let proof = self.proof(chip, bytes, region, &resume.proof)?;
            return resume_context(
                chip,
                region,
                &resume.plan,
                input,
                &pallas,
                &vesta,
                &proof,
                sigma,
            )
            .map(Opened::Resumed);
        }
        let source = &self.source;
        let predecessor = input.predecessor.as_ref().ok_or(LayoutError::Synthesis)?;
        let key = cells.key(chip, region, &source.plan.predecessor_key)?;
        let proof = self.proof(chip, bytes, region, &source.predecessor.proof)?;
        verify_predecessor(
            chip,
            region,
            source.plan.context().operation(),
            &key,
            predecessor.public,
            input.successor.public,
            predecessor.pallas,
            predecessor.vesta,
            &proof,
        )
        .map(Opened::First)
    }

    /// Fold every Pallas obligation of the stage and return its public frame. `selected`
    /// is the incoming obligation of a terminal that has one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn close(
        &self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        input: &ContextInputs<'_>,
        opened: &Opened,
        selected: Option<&(SelectedPallasCells, IncomingVestaCells)>,
        verified: &[VerifiedQCells],
        sigma: &[SigmaBindingCells],
        fold: &ProofMessageCells,
    ) -> Result<Vec<Word<Fp>>, LayoutError> {
        match (&self.continuation, opened) {
            (None, Opened::First(predecessor)) => close_first(
                chip,
                region,
                self.source.plan.context(),
                input,
                Some(predecessor),
                verified,
                sigma,
                Some(fold),
                &self.source.plan.pallas,
            )?
            .words(chip, region),
            (Some(resume), Opened::Resumed(resumed)) => {
                let closed = close_stage(
                    chip,
                    region,
                    &resume.plan,
                    resumed,
                    None,
                    selected.map(|(pallas, _)| pallas),
                    selected.map(|(_, vesta)| vesta),
                    verified,
                    fold,
                )?;
                if resume.plan.is_terminal() {
                    closed.words(chip, region, input.successor.public)
                } else {
                    closed.continuation()?.words(chip, region)
                }
            }
            _ => Err(LayoutError::Synthesis),
        }
    }
}

impl<R: StagedRelation> Circuit<Fp> for Stage<R> {
    type Config = StageConfig;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = usize;

    fn without_witnesses(&self) -> Self {
        Self {
            fold: PrivateFoldBytes::unknown(),
            known: false,
            ..self.clone()
        }
    }

    // Only terminal keys enter the uniform tagged-three Omega catalog. Each internal
    // key is pinned by its exact W continuation.
    fn params(&self) -> usize {
        if self.is_terminal() {
            TERMINAL_RANGE_BUSES
        } else {
            R::INTERNAL_RANGE_BUSES
        }
    }

    fn configure_with_params(meta: &mut ConstraintSystem<Fp>, range_buses: usize) -> StageConfig {
        StageConfig::configure(meta, range_buses)
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> StageConfig {
        Self::configure_with_params(meta, R::INTERNAL_RANGE_BUSES)
    }

    fn synthesize(
        &self,
        config: StageConfig,
        layouter: impl Layouter<Fp>,
    ) -> Result<(), LayoutError> {
        R::synthesize(self, config, layouter)
    }
}
