//! Installation, original-key import and witnessless sources of a staged operation.

use std::sync::Arc;

use ff::Field;
use group::CurveAffine;
use iroha_pasta::{CancellationToken, Ep, EpAffine, Eq, EqAffine, Fp, Fq};
use iroha_plonk::{
    DescriptorBinding, VerifyingKey,
    cs::CurveV1,
    keys::{BuiltinSourceMemberV1, SourceAdmissionSealV2, pk::artifact::ReadConfig},
};
use iroha_plonk_recursion::{AccumulatorT, K, verifier::VerifierPlan};

use super::{
    Continuation, Plan, Predecessor, Prepared, Prover, QInput, Stage, StagedRelation,
    TERMINAL_RANGE_BUSES,
};
use crate::{
    a_relation::{
        QProofPlan,
        native::{
            Error,
            artifact::{KeyArtifact, source_descriptor},
            identity::ProverInstanceV1,
            support::{admit_original, artifact_metadata, wrapper_source},
        },
        split::{SplitPlan, WCircuit, WKey},
    },
    omega::OmegaPlan,
    original_admission::OriginalAdmission,
    private_fold::PrivateFoldBytes,
};

impl<R: StagedRelation> Prover<R> {
    /// Install the verifier metadata of every stage without retaining a proving key.
    ///
    /// The owner authenticates the scheme and the compiled-source catalog first. This
    /// checks each A against its compiled source profile and each W against its stage;
    /// `import_a` and `import_w` check the original keys.
    ///
    /// # Errors
    /// A stage count outside the compiled schedules, or a key with another profile.
    pub fn from_artifacts(
        plan: Plan<R>,
        a: Vec<KeyArtifact<Eq>>,
        w: Vec<KeyArtifact<Ep>>,
    ) -> Result<Self, Error> {
        let count = plan.context().stage_count();
        if !R::A_STAGES.contains(&count) || a.len() != count || w.len() + 1 != count {
            return Err(Error::Artifact);
        }
        let profile =
            |range_buses| source_descriptor::<Stage<R>>(range_buses).ok_or(Error::Artifact);
        let internal = profile(R::INTERNAL_RANGE_BUSES)?;
        let terminal = profile(TERMINAL_RANGE_BUSES)?;
        for (stage, artifact) in a.iter().enumerate() {
            let expected = if stage + 1 == count {
                &terminal
            } else {
                &internal
            };
            if artifact.binding() != expected {
                return Err(Error::Artifact);
            }
            VerifierPlan::new(artifact.binding().clone(), plan.vesta.clone())
                .map_err(|_| Error::Artifact)?;
        }
        let wrappers = w
            .iter()
            .enumerate()
            .map(|(stage, artifact)| {
                artifact_metadata(
                    artifact,
                    CurveV1::Pallas,
                    &[1, 2, 16],
                    &OmegaPlan::instance_types(),
                )?;
                WKey::from_artifact(
                    plan.context(),
                    stage,
                    artifact.binding().clone(),
                    plan.pallas.clone(),
                    artifact.key().clone(),
                )
                .map_err(|_| Error::Artifact)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            plan,
            a,
            w,
            wrappers,
            identity: ProverInstanceV1::fresh(),
        })
    }

    /// Import one original A key against the exact compiled stage and installed verifier.
    /// Only a compact admission seal is retained, never proving buffers or original bytes.
    ///
    /// # Errors
    /// Wrong stage or size, a changed source table, or another verifier.
    pub fn import_a(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_a_cancellable(stage, original, config, None)
    }

    /// [`Self::import_a`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::import_a`], or cancellation without a partial installed key.
    pub fn import_a_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.admit_a(
            stage,
            original,
            config,
            OriginalAdmission::Strict,
            cancellation,
        )
    }

    /// Admit an exact original A key through a closed built-in source.
    ///
    /// Every plan, profile and installed-key check still applies. The member attests only
    /// its pinned relation, so the installation owner must bind this plan to the complete
    /// selected profile; proving still reconstructs the source and rejects another one.
    ///
    /// # Errors
    /// As [`Self::import_a_cancellable`], or a mismatch with the closed member.
    pub fn import_a_builtin_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        member: BuiltinSourceMemberV1,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.admit_a(
            stage,
            original,
            config,
            OriginalAdmission::Builtin(member),
            cancellation,
        )
    }

    fn admit_a(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        admission: OriginalAdmission,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let artifact = self.a.get(stage).ok_or(Error::Artifact)?;
        admit_original(
            artifact,
            original,
            &self.plan.vesta,
            config,
            admission,
            cancellation,
            || {
                let previous = stage.checked_sub(1).map(|w| self.wrappers[w].clone());
                self.plan.source_circuit(stage, previous)
            },
        )
    }

    /// Import one original W key bound to the exact preceding A verifier and stage.
    /// Only a compact admission seal is retained.
    ///
    /// # Errors
    /// Wrong stage or size, a changed source table, or another verifier.
    pub fn import_w(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.import_w_cancellable(stage, original, config, None)
    }

    /// [`Self::import_w`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::import_w`], or cancellation without a partial installed key.
    pub fn import_w_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.admit_w(
            stage,
            original,
            config,
            OriginalAdmission::Strict,
            cancellation,
        )
    }

    /// Admit an exact original W key through a closed built-in source, under the same
    /// conditions as [`Self::import_a_builtin_cancellable`].
    ///
    /// # Errors
    /// As [`Self::import_w_cancellable`], or a mismatch with the closed member.
    pub fn import_w_builtin_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        member: BuiltinSourceMemberV1,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.admit_w(
            stage,
            original,
            config,
            OriginalAdmission::Builtin(member),
            cancellation,
        )
    }

    fn admit_w(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        admission: OriginalAdmission,
        cancellation: Option<&CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let artifact = self.w.get(stage).ok_or(Error::Artifact)?;
        admit_original(
            artifact,
            original,
            &self.plan.pallas,
            config,
            admission,
            cancellation,
            || {
                let a = &self.a[stage];
                self.plan.wrapper_source(stage, a.binding(), a.key())
            },
        )
    }
}

impl<R: StagedRelation> Plan<R> {
    /// Reconstruct one compiled A source without witnesses, for sequential tooling.
    /// A1 takes no wrapper; every continuation pins its immediately preceding W.
    ///
    /// # Errors
    /// Out-of-range stage, a missing or extra wrapper, or a wrapper of another stage.
    pub fn source_circuit(&self, stage: usize, previous: Option<WKey>) -> Result<Stage<R>, Error> {
        if stage >= self.context().stage_count() || (stage == 0) != previous.is_none() {
            return Err(Error::Artifact);
        }
        let source = Arc::new(self.blank()?);
        let (pallas, vesta) = (&source.predecessor.pallas, &source.predecessor.vesta);
        let continuation = match previous {
            None => None,
            Some(wrapper) => {
                let plan = SplitPlan::new(self.context().clone(), stage, wrapper, &self.pallas)
                    .map_err(|_| Error::Artifact)?;
                Some(Continuation {
                    proof: vec![0; plan.wrap().verifier().proof_length()],
                    carried: pallas.clone(),
                    vesta: vesta.clone(),
                    plan,
                })
            }
        };
        Ok(Stage {
            pallas: pallas.clone(),
            source,
            continuation,
            fold: PrivateFoldBytes::unknown(),
            known: false,
        })
    }

    /// Reconstruct the W source bound to this stage's exact A verifier, without
    /// witnesses. Original-key import uses the same source.
    ///
    /// # Errors
    /// Terminal or out-of-range stage, another source profile or an invalid A verifier.
    pub fn wrapper_source(
        &self,
        stage: usize,
        binding: &DescriptorBinding,
        key: &VerifyingKey<Eq>,
    ) -> Result<WCircuit, Error> {
        wrapper_source::<Stage<R>>(
            self.context(),
            &self.vesta,
            R::INTERNAL_RANGE_BUSES,
            stage,
            binding,
            key,
        )
    }

    /// Placeholder preparation with this plan's exact tape sizes. Its claims are never
    /// decided or exposed: the caller synthesizes it with every witness unknown.
    fn blank(&self) -> Result<Prepared<R>, Error> {
        let operation = self.context().operation();
        let omega = operation.omega().ok_or(Error::Artifact)?;
        let pallas = AccumulatorT::<Ep>::new(EpAffine::generator(), [Fq::ONE; K])
            .map_err(|_| Error::Artifact)?;
        let vesta = AccumulatorT::<Eq>::new(EqAffine::generator(), [Fp::ONE; K])
            .map_err(|_| Error::Artifact)?;
        let q = (0..operation.q_count())
            .map(|index| blank_q(operation.q(index).ok_or(Error::Artifact)?))
            .collect::<Result<_, _>>()?;
        Ok(Prepared {
            plan: self.clone(),
            originals: R::blank(self)?,
            part: vesta.as_input(),
            predecessor: Predecessor {
                proof: vec![0; omega.proof_length()],
                opening: pallas.as_input(),
                pallas,
                vesta,
            },
            q,
            q_openings: Vec::new(),
            selected: Vec::new(),
        })
    }
}

fn blank_q(fixed: &QProofPlan) -> Result<QInput, Error> {
    let verifier = fixed.verifier();
    let instances = verifier
        .binding()
        .descriptor()
        .instance_lengths
        .iter()
        .map(|length| {
            usize::try_from(*length)
                .map(|length| vec![Fq::ZERO; length])
                .map_err(|_| Error::Artifact)
        })
        .collect::<Result<_, _>>()?;
    Ok(QInput {
        proof: vec![0; verifier.proof_length()],
        instances,
    })
}
