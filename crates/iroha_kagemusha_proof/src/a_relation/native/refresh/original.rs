//! One-at-a-time original-key intake for the exact installed Refresh stage sources.
//!
//! Metadata installation retains no PK or original bytes. Each importer builds the
//! exact unknown source, validates original tables and installed VK, and returns one
//! compact source-admission seal without constructing proving FFTs or masks. Proving reconstructs only this
//! admitted source and releases its temporary PK before verification and decisions.

use super::*;
use crate::a_relation::native::support::{artifact_metadata, original_bounds, wrapper_source};
use iroha_plonk::{cs::CurveV1, keys::pk::artifact::ReadConfig};

impl Prover {
    /// Install complete four- or seven-stage verifier metadata without retaining any PK.
    ///
    /// The owner authenticates the scheme, provider, root and exact compiled-source
    /// catalog before calling this constructor. Metadata matching alone is not original
    /// source verification. Use `import_a`/`import_w` for strict original-key intake;
    /// every proving call checks the full admitted D/V identity before any fold.
    /// No operation input chooses the profile or stage schedule.
    /// # Errors
    /// Missing source, nonuniform A profile, curve/public schema or W schema.
    pub fn from_artifacts(
        plan: Plan,
        a: Vec<KeyArtifact<Eq>>,
        w: Vec<KeyArtifact<Ep>>,
    ) -> Result<Self, Error> {
        let count = plan.context.stage_count();
        if !matches!(count, BASIC_A_STAGE_COUNT | QUOTA_A_STAGE_COUNT)
            || a.len() != count
            || w.len() + 1 != count
        {
            return Err(Error::Artifact);
        }
        let expected =
            super::super::artifact::source_descriptor::<StageCircuit>(()).ok_or(Error::Artifact)?;
        for artifact in &a {
            artifact_metadata(artifact, CurveV1::Vesta, &[69], &[InstanceType::Bounded])?;
            if artifact.binding() != &expected {
                return Err(Error::Artifact);
            }
        }
        let mut wrappers = Vec::with_capacity(w.len());
        for (stage, artifact) in w.iter().enumerate() {
            artifact_metadata(
                artifact,
                CurveV1::Pallas,
                &[1, 2, 16],
                &crate::omega::OmegaPlan::instance_types(),
            )?;
            wrappers.push(
                WKey::from_artifact(
                    &plan.context,
                    stage,
                    artifact.binding().clone(),
                    plan.pallas.clone(),
                    artifact.key().clone(),
                )
                .map_err(|_| Error::Artifact)?,
            );
        }
        Ok(Self {
            plan,
            a,
            w,
            wrappers,
            identity: ProverInstanceV1::fresh(),
        })
    }

    /// Import one original A PK against the exact compiled stage and installed verifier.
    ///
    /// Unknown source inputs cannot create a `Prepared` operation or accepted claim.
    /// The imported proving buffers are dropped before returning a compact source-admission seal;
    /// the producer retains neither proving buffers nor original bytes.
    /// # Errors
    /// Wrong stage/cap, changed source/copy/selector/commitment tables or installed VK.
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
        let circuit = self.plan.source_circuit(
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

    /// Import one original W PK bound to this exact preceding A verifier and stage.
    /// The producer keeps only verifier metadata after this returned key is released.
    /// # Errors
    /// Wrong stage/cap, changed source/copy/selector/commitment tables or installed VK.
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
    /// Reconstruct one compiled unknown A source for sequential offline tooling.
    /// A1 takes no wrapper; every continuation pins its immediately preceding W.
    /// This creates no prepared operation, accepted claim or monetary authority.
    /// # Errors
    /// Out-of-range stage, missing/extra wrapper or wrong fixed stage/context.
    pub fn source_circuit(
        &self,
        stage: usize,
        previous: Option<WKey>,
    ) -> Result<StageCircuit, Error> {
        if stage >= self.context.stage_count() || (stage == 0) != previous.is_none() {
            return Err(Error::Artifact);
        }
        let first = FirstCircuit::blank(self)?;
        Ok(if stage == 0 {
            StageCircuit {
                inner: StageData::First(Box::new(first)),
            }
        } else {
            let split = SplitPlan::new(
                self.context.clone(),
                stage,
                previous.ok_or(Error::Artifact)?,
                &self.pallas,
            )
            .map_err(|_| Error::Artifact)?;
            StageCircuit {
                inner: StageData::Continued(Box::new(ContinuationCircuit::blank(first, split)?)),
            }
        })
    }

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
        wrapper_source::<StageCircuit>(&self.context, &self.vesta, (), stage, binding, key)
    }
}

impl FirstCircuit {
    fn blank(plan: &Plan) -> Result<Self, Error> {
        use crate::admin_sigma::{RefreshKind, RefreshUpdateWitness};
        let operation = plan.context.operation();
        let variant = operation.frame().variant();
        let kinds = object_kinds(variant)?;
        let class = operation
            .sigma()
            .and_then(|sigma| sigma.class(0))
            .ok_or(Error::Artifact)?;
        let predecessor = operation.omega().ok_or(Error::Artifact)?;
        let state = StateWitness {
            core: [Fp::ZERO; 29],
            rest: [Fp::ZERO; 6],
            lineage: [Fp::ZERO; 18],
        };
        let mut q_instances = Vec::new();
        let mut q_proofs = Vec::new();
        for index in 0..3 {
            let q = operation.q(index).ok_or(Error::Artifact)?;
            q_instances.push(
                q.verifier()
                    .binding()
                    .descriptor()
                    .instance_lengths
                    .iter()
                    .map(|length| {
                        usize::try_from(*length)
                            .map(|length| vec![Fq::ZERO; length])
                            .map_err(|_| Error::Artifact)
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );
            q_proofs.push(vec![0; q.verifier().proof_length()]);
        }
        let kind = match variant {
            Variant::RefreshCredential => RefreshKind::Credential,
            Variant::RefreshSchemePolicy => RefreshKind::SchemePolicy,
            Variant::RefreshQuotaShare => RefreshKind::QuotaShare,
            Variant::RefreshTimeAnchor => RefreshKind::TimeAnchor,
            _ => return Err(Error::Artifact),
        };
        let source = CircuitSources {
            maps: Maps {
                witness: RefreshWitness {
                    predecessor: state,
                    successor: state,
                    statement: [Fp::ZERO; 26],
                    update: RefreshUpdateWitness {
                        kind,
                        digest: Fp::ZERO,
                        scheme: [Fp::ZERO; 2],
                        asset: [Fp::ZERO; 2],
                        wallet: [Fp::ZERO; 2],
                        counter: Fp::ZERO,
                        issued_at_ms: Fp::ZERO,
                        expires_at_ms: Fp::ZERO,
                        root: Fp::ZERO,
                        controls: Fp::ZERO,
                        fee_schedule: Fp::ZERO,
                    },
                },
                quota: (variant == Variant::RefreshQuotaShare).then_some(QuotaInput {
                    old: [[Fp::ZERO; 4]; 64],
                    windows: [[Fp::ZERO; 4]; 64],
                    used: [Fp::ZERO; 64],
                    issued: Fp::ZERO,
                    window_count: Fp::ZERO,
                }),
            },
            objects: kinds.map(|kind| SignedTape {
                kind,
                bytes: vec![0; kind.body_len() + 64],
            }),
            variant,
            sigma: vec![0; class.verifier().proof_length()],
            q_instances,
            q_proofs,
            signature_schemas: plan.signatures.clone(),
            predecessor: CircuitPredecessor {
                key: plan.predecessor_key.clone(),
                proof: vec![0; predecessor.proof_length()],
                pallas: None,
                vesta: None,
            },
            params: plan.pallas.clone(),
            policy: plan.policy,
        };
        Ok(Self {
            source: Arc::new(source),
            plan: plan.context.clone(),
            fold: crate::private_fold::PrivateFoldBytes::unknown(),
            known: false,
        })
    }
}
impl ContinuationCircuit {
    fn blank(first: FirstCircuit, plan: SplitPlan) -> Result<Self, Error> {
        if !(1..first.plan.stage_count()).contains(&plan.stage()) {
            return Err(Error::Artifact);
        }
        Ok(Self {
            first,
            wrapper: vec![0; plan.wrap().verifier().proof_length()],
            vesta: None,
            fold: crate::private_fold::PrivateFoldBytes::unknown(),
            carried: None,

            plan,
        })
    }
}

#[cfg(test)]
mod original_metadata_tests {
    use super::*;
    use crate::a_relation::native::support::{DESCRIPTOR_MAX_BYTES, VERIFYING_KEY_MAX_BYTES};

    #[test]
    fn malformed_original_metadata_rejects_before_source_or_prover_admission() {
        // Raw codec refusals migrated from the superseded all-keys-at-once
        // constructor. The current catalog bounds these originals before reading;
        // metadata installation and one-key source imports remain separate owners.
        for bytes in [vec![], vec![1], vec![0; DESCRIPTOR_MAX_BYTES + 1]] {
            assert!(DescriptorBinding::decode_v2(&bytes).is_err());
        }
        let binding = super::super::super::artifact::source_descriptor::<StageCircuit>(()).unwrap();
        for bytes in [vec![], vec![1], vec![0; VERIFYING_KEY_MAX_BYTES + 1]] {
            assert!(VerifyingKey::<Eq>::read(&bytes, &binding).is_err());
        }
    }
}
