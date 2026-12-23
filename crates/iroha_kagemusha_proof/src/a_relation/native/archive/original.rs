//! Strict one-at-a-time original Archive PK intake against every compiled owner.

use super::*;
use crate::a_relation::native::support::{original_bounds, wrapper_source};
use iroha_plonk::keys::pk::artifact::ReadConfig;

impl Prover {
    /// Import one original A PK using this fixed owner's unknown source.
    /// Strict admission returns only a compact seal without constructing proving FFTs or masks.
    /// # Errors
    /// Wrong stage/cap, changed source/copy/selector tables or installed verifier.
    pub fn import_a(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_a_cancellable(stage, original, config, None)
    }
    /// Import the same original with an explicit operation cancellation signal.
    /// # Errors
    /// As the ordinary import, or cancellation without a partial installed key.
    pub fn import_a_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_a_with_admission_cancellable(
            stage,
            original,
            config,
            crate::original_admission::OriginalAdmission::Strict,
            cancellation,
        )
    }

    /// Admit an exact original through an explicitly selected closed built-in source.
    /// All typed plan, source-profile and installed-key checks remain mandatory.
    /// The member attests only its pinned relation. The installation owner must
    /// bind this supplied plan to the complete selected built-in profile; a
    /// same-schema foreign plan is not certified by membership. Proof-time source
    /// reconstruction remains mandatory and rejects a different actual source.
    /// # Errors
    /// The ordinary importer errors, closed-member mismatch, or cancellation.
    #[allow(clippy::too_many_arguments)]
    pub fn import_a_builtin_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        member: iroha_plonk::keys::BuiltinSourceMemberV1,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        self.import_a_with_admission_cancellable(
            stage,
            original,
            config,
            crate::original_admission::OriginalAdmission::Builtin(member),
            cancellation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn import_a_with_admission_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        admission: crate::original_admission::OriginalAdmission,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Eq>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let artifact = self.a.get(stage).ok_or(Error::Artifact)?;
        original_bounds(original, artifact.binding().n(), config)?;
        let source = self.plan.source_circuit(
            stage,
            stage
                .checked_sub(1)
                .map(|previous| self.wrappers[previous].clone()),
        )?;
        let key = admission.admit(
            original,
            artifact.binding(),
            artifact.key(),
            &self.plan.vesta,
            &source,
            config,
            cancellation,
        )?;
        artifact
            .require_source_bound(&key.view())
            .map_err(|_| Error::Artifact)?;
        let (_, _, seal) = key.into_parts();
        Ok(seal)
    }

    /// Import one original W PK bound to the exact preceding A verifier and stage.
    /// The returned key is the only proving buffer owned by this call.
    /// # Errors
    /// Wrong stage/cap, changed original source tables or installed verifier.
    pub fn import_w(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.import_w_cancellable(stage, original, config, None)
    }
    /// Import the same original with an explicit operation cancellation signal.
    /// # Errors
    /// As the ordinary import, or cancellation without a partial installed key.
    pub fn import_w_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.import_w_with_admission_cancellable(
            stage,
            original,
            config,
            crate::original_admission::OriginalAdmission::Strict,
            cancellation,
        )
    }

    /// Admit an exact original through an explicitly selected closed built-in source.
    /// All typed plan, source-profile and installed-key checks remain mandatory.
    /// The member attests only its pinned relation. The installation owner must
    /// bind this supplied plan to the complete selected built-in profile; a
    /// same-schema foreign plan is not certified by membership. Proof-time source
    /// reconstruction remains mandatory and rejects a different actual source.
    /// # Errors
    /// The ordinary importer errors, closed-member mismatch, or cancellation.
    #[allow(clippy::too_many_arguments)]
    pub fn import_w_builtin_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        member: iroha_plonk::keys::BuiltinSourceMemberV1,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        self.import_w_with_admission_cancellable(
            stage,
            original,
            config,
            crate::original_admission::OriginalAdmission::Builtin(member),
            cancellation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn import_w_with_admission_cancellable(
        &self,
        stage: usize,
        original: &[u8],
        config: ReadConfig,
        admission: crate::original_admission::OriginalAdmission,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<SourceAdmissionSealV2<Ep>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let artifact = self.w.get(stage).ok_or(Error::Artifact)?;
        original_bounds(original, artifact.binding().n(), config)?;
        let a = &self.a[stage];
        let circuit = self.plan.wrapper_source(stage, a.binding(), a.key())?;
        let key = admission.admit(
            original,
            artifact.binding(),
            artifact.key(),
            &self.plan.pallas,
            &circuit,
            config,
            cancellation,
        )?;
        artifact
            .require_source_bound(&key.view())
            .map_err(|_| Error::Artifact)?;
        let (_, _, seal) = key.into_parts();
        Ok(seal)
    }
}

impl Plan {
    /// Reconstruct the unknown W source bound to this stage's exact A verifier.
    /// The strict original importer uses this same source factory.
    /// # Errors
    /// Terminal/out-of-range stage, foreign source profile or invalid A verifier.
    pub fn wrapper_source(
        &self,
        stage: usize,
        binding: &DescriptorBinding,
        key: &VerifyingKey<Eq>,
    ) -> Result<WCircuit, Error> {
        wrapper_source::<StageCircuit>(
            self.context(),
            &self.vesta,
            INTERNAL_RANGE_BUSES,
            stage,
            binding,
            key,
        )
    }

    /// Reconstruct one exact unknown owner source for sequential artifact tooling.
    /// A1 takes no wrapper; every successor pins its actual preceding W verifier.
    /// This contains no usable witness, accepted `Prepared` value or checkpoint.
    /// # Errors
    /// Wrong stage, missing/extra wrapper or another fixed context/stage identity.
    pub fn source_circuit(
        &self,
        stage: usize,
        previous: Option<WKey>,
    ) -> Result<StageCircuit, Error> {
        if stage >= self.context().stage_count() || (stage == 0) != previous.is_none() {
            return Err(Error::Artifact);
        }
        let source = Prepared::unknown_source(self)?;
        let (pallas, vesta) = source.predecessor_claims().clone();
        let continuation = if stage == 0 {
            None
        } else {
            let plan = SplitPlan::new(
                self.context().clone(),
                stage,
                previous.ok_or(Error::Artifact)?,
                &self.pallas,
            )
            .map_err(|_| Error::Artifact)?;
            Some(Continuation {
                proof: vec![0; plan.wrap().verifier().proof_length()],
                carried: pallas.clone(),
                vesta: vesta.clone(),
                plan,
            })
        };
        Ok(StageCircuit {
            inner: Stage {
                source,
                continuation,
                pallas: pallas.clone(),
                fold: crate::private_fold::PrivateFoldBytes::unknown(),
                known: false,
            },
        })
    }
}
