//! General native preparation from authenticated public context and existing wallet secrets.
//! No plaintext witness is encoded, persisted or returned by this owner.
use super::*;

#[path = "preparation/custody.rs"]
mod custody;
use crate::privacy_engines::{
    atomic_private_settlement::{
        audit::{
            PrivateSettlementAuditCryptoErrorV1, private_settlement_capsule_plaintext_fits_v1,
            seal_private_settlement_audit_capsule_v1_with_rng,
        },
        relation::{
            AtomicPrivateSettlementRelationErrorV1, atomic_private_settlement_program_id_v1,
        },
    },
    ivm_private_note::derive_note_nullifier_for_namespace_v1,
    proof_managed_accumulator::{
        ProofManagedAccumulatorErrorV1, append_proof_managed_commitments_v1,
        validate_proof_managed_frontier_v1,
    },
    prover_randomness::{TryCryptoProverRandomnessErrorV1, derive_healthy_try_crypto_seed_v1},
};
pub use custody::*;
use iroha_data_model::{
    nexus::{
        PrivateSettlementAuditAadV1, PrivateSettlementCapsulePaddingV1,
        PrivateSettlementProofProfileV1, VerifiedPrivateSettlementOpeningsV1,
    },
    privacy::{
        PrivacyNamespaceScopeV1, PrivacyPoolProgramNamespaceV1, PrivacyRootV1,
        PrivacyRuntimeNamespaceV1, PrivacyRuntimeProtocolIdV1,
    },
};

/// Wallet-owned original openings and signatures, consumed once by native preparation.
///
/// The wallet reserves notes durably before returning this value, binds authorizations to the
/// independently requested business terms, and can recover that same reservation. Neither this
/// type nor its secret inputs have a serialization implementation.
pub struct AtomicPrivateSettlementAuthorizedWalletLegV1 {
    plaintext: PrivateSettlementAuditPlaintextV1,
    inputs: [AtomicPrivateSettlementInputSecretV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
}
impl AtomicPrivateSettlementAuthorizedWalletLegV1 {
    /// Move original authorized openings and membership secrets into native custody.
    #[must_use]
    pub fn new(
        plaintext: PrivateSettlementAuditPlaintextV1,
        inputs: [AtomicPrivateSettlementInputSecretV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
    ) -> Self {
        Self { plaintext, inputs }
    }
    /// Inspect business terms before moving witnesses into the bounded producer.
    #[must_use]
    pub fn plaintext(&self) -> &PrivateSettlementAuditPlaintextV1 {
        &self.plaintext
    }
}
impl std::fmt::Debug for AtomicPrivateSettlementAuthorizedWalletLegV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AtomicPrivateSettlementAuthorizedWalletLegV1(<restricted>)")
    }
}

/// A leg's canonical audit plaintext does not fit the capsule class its governed policy fixes.
///
/// This refusal is local to the wallet's owner. It holds the leg ordinal, the governed class and
/// the exact canonical plaintext length in memory; the length is reachable only through
/// [`Self::plaintext_bytes`]. Display names the leg and the class only, Debug redacts the length,
/// and the type has no codec, so the length never reaches a journal, wire, bridge diagnostic,
/// log or telemetry record through it. It names no other class: settlement never retries a leg
/// in a class its policy does not fix.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AtomicPrivateSettlementCapsuleFitErrorV1 {
    leg_ordinal: u8,
    class: PrivateSettlementCapsulePaddingV1,
    plaintext_bytes: usize,
}
impl AtomicPrivateSettlementCapsuleFitErrorV1 {
    /// Ordinal of the refused leg in its intent.
    #[must_use]
    pub fn leg_ordinal(&self) -> u8 {
        self.leg_ordinal
    }
    /// Padding class the leg's governed audit policy fixes.
    #[must_use]
    pub fn class(&self) -> PrivateSettlementCapsulePaddingV1 {
        self.class
    }
    /// Exact canonical plaintext length of the refused leg, for the wallet's owner only.
    /// It depends on private controllers, signers and memo: never journal, log or send it.
    #[must_use]
    pub fn plaintext_bytes(&self) -> usize {
        self.plaintext_bytes
    }
}
impl std::fmt::Debug for AtomicPrivateSettlementCapsuleFitErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtomicPrivateSettlementCapsuleFitErrorV1")
            .field("leg_ordinal", &self.leg_ordinal)
            .field("class", &self.class)
            .field("plaintext_bytes", &format_args!("<redacted>"))
            .finish()
    }
}
impl std::fmt::Display for AtomicPrivateSettlementCapsuleFitErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "private settlement leg {} does not fit the {:?} audit capsule class its policy fixes",
            self.leg_ordinal, self.class
        )
    }
}
impl std::error::Error for AtomicPrivateSettlementCapsuleFitErrorV1 {}

/// Require a canonical audit plaintext of `plaintext_bytes` to fit the governed `class`.
///
/// The decision is the sealer's own frame-capacity calculation
/// ([`private_settlement_capsule_plaintext_fits_v1`]), so the boundaries agree exactly: an
/// empty plaintext and one byte above the class capacity are refused.
/// # Errors
/// The local typed fit refusal for this leg and class.
pub fn check_atomic_private_settlement_capsule_fit_v1(
    leg_ordinal: u8,
    class: PrivateSettlementCapsulePaddingV1,
    plaintext_bytes: usize,
) -> Result<(), AtomicPrivateSettlementCapsuleFitErrorV1> {
    if private_settlement_capsule_plaintext_fits_v1(class, plaintext_bytes) {
        return Ok(());
    }
    Err(AtomicPrivateSettlementCapsuleFitErrorV1 {
        leg_ordinal,
        class,
        plaintext_bytes,
    })
}

/// Closed preparation failures preserve the existing cryptographic/resource causes.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum AtomicPrivateSettlementPreparationErrorV1 {
    /// Context, user intent or exact signed opening does not agree.
    #[error("private preparation context or authorized opening differs")]
    Binding,
    /// The leg's exact canonical plaintext does not fit its governed capsule class.
    #[error(transparent)]
    CapsuleFit(#[from] AtomicPrivateSettlementCapsuleFitErrorV1),
    /// Existing canonical codec failed without exposing witness contents.
    #[error("private preparation canonical encoding failed")]
    Encoding,
    /// Native wallet validation failed.
    #[error(transparent)]
    Wallet(#[from] AtomicPrivateSettlementWalletErrorV1),
    /// Original compact-frontier validation or append failed.
    #[error(transparent)]
    Frontier(#[from] ProofManagedAccumulatorErrorV1),
    /// Existing exact relation validation or compilation failed.
    #[error(transparent)]
    Relation(#[from] AtomicPrivateSettlementRelationErrorV1),
    /// Governed capsule sealing failed.
    #[error(transparent)]
    Audit(#[from] PrivateSettlementAuditCryptoErrorV1),
    /// Original cryptographic source is unavailable or unhealthy.
    #[error(transparent)]
    Randomness(#[from] TryCryptoProverRandomnessErrorV1),
    /// Genuine prover or mandatory independent verification failed.
    #[error(transparent)]
    Proof(#[from] AtomicPrivateSettlementProofErrorV1),
}

/// Prepare original input commitments and nullifiers before the wallet signs its payer body.
///
/// This consumes no signature authority and constructs no incomplete public statement. The
/// wallet retains these same notes and secrets in its existing reservation; the native producer
/// later rederives and checks every value before proving membership and conservation.
/// # Errors
/// Invalid intent/leg, wrong fixed input shape, substituted spending authority or duplicate input.
pub fn prepare_atomic_private_settlement_authorization_inputs_v1(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: u8,
    openings: &mut [PrivateSettlementAuditNoteOpeningV1],
    spending_secrets: &[[u8; 32]; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
) -> Result<
    [PrivacyNullifierV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
    AtomicPrivateSettlementPreparationErrorV1,
> {
    prepare_authorization_inputs_v1(
        LegIntentV1::Ordinary(intent),
        ordinal,
        openings,
        spending_secrets,
    )
}

/// Derive input openings and stable nullifiers for signatures on a priced leg.
/// Inactive covers take the priced bundle identifier in their memo domain.
///
/// # Errors
/// An invalid priced intent, foreign leg, wrong shape, bad secret or duplicate nullifier.
pub fn prepare_priced_private_settlement_authorization_inputs_v1(
    intent: &PricedSettlementIntentV1,
    ordinal: u8,
    openings: &mut [PrivateSettlementAuditNoteOpeningV1],
    spending_secrets: &[[u8; 32]; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
) -> Result<
    [PrivacyNullifierV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
    AtomicPrivateSettlementPreparationErrorV1,
> {
    prepare_authorization_inputs_v1(
        LegIntentV1::Priced(intent),
        ordinal,
        openings,
        spending_secrets,
    )
}

fn prepare_authorization_inputs_v1(
    intent: LegIntentV1<'_>,
    ordinal: u8,
    openings: &mut [PrivateSettlementAuditNoteOpeningV1],
    spending_secrets: &[[u8; 32]; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
) -> Result<
    [PrivacyNullifierV1; PRIVATE_SETTLEMENT_INPUT_SLOTS_V1],
    AtomicPrivateSettlementPreparationErrorV1,
> {
    use AtomicPrivateSettlementPreparationErrorV1 as E;
    intent.validate().map_err(|_| E::Binding)?;
    let leg = intent
        .material()
        .legs
        .get(usize::from(ordinal))
        .ok_or(E::Binding)?;
    if openings.len() != PRIVATE_SETTLEMENT_INPUT_SLOTS_V1 {
        return Err(E::Binding);
    }
    for (opening, secret) in openings.iter().zip(spending_secrets) {
        if derive_note_authority_v1(secret).map_err(|_| E::Binding)? != opening.spending_authority {
            return Err(E::Binding);
        }
    }
    prepare_input_openings_from_bound_context_v1(intent, ordinal, openings)?;
    let program = atomic_private_settlement_program_id_v1()?;
    let mut nullifiers = [PrivacyNullifierV1::new([0; 32]); PRIVATE_SETTLEMENT_INPUT_SLOTS_V1];
    for (index, (opening, secret)) in openings.iter().zip(spending_secrets).enumerate() {
        nullifiers[index] = derive_note_nullifier_for_namespace_v1(
            leg.pool_id,
            program,
            secret,
            &opening.rho,
            opening.commitment,
        )
        .map_err(|_| E::Binding)?;
    }
    if nullifiers[0] == nullifiers[1] {
        return Err(E::Binding);
    }
    Ok(nullifiers)
}

/// Plan, seal, prove and self-verify a general non-bootstrap private pool transition.
///
/// Only the existing fixed 2-input/3-output relation is used. Before proving, the original
/// frontier is rehashed, stable nullifiers and ordered outputs are checked against the exact
/// authenticated replay tables, and original payer/view authorizations are verified by the
/// existing relation. The draft is deliberately incomplete until actual values exist; no fake
/// proof, ciphertext or nonzero placeholder is accepted as an authenticated artifact. The
/// capsule class is the one the leg's verified audit policy revision fixes; the caller does not
/// choose it. A leg whose exact canonical plaintext does not fit that class is refused with the
/// local typed [`AtomicPrivateSettlementCapsuleFitErrorV1`] before any nullifier, output or
/// proof work.
/// # Errors
/// Foreign context/intent, unavailable original secrets/entropy, bad authorization or membership,
/// replay conflict, malformed frontier, capsule class fit, fixed resource refusal or
/// proof/self-verification failure.
pub fn prepare_atomic_private_settlement_leg_v1(
    manifest: &PrivateSettlementProofIntentV1,
    ordinal: u8,
    context: &VerifiedPrivateSettlementOpeningsV1<'_, '_>,
    wallet: AtomicPrivateSettlementAuthorizedWalletLegV1,
) -> Result<AtomicPrivateSettlementPreparedLegV1, AtomicPrivateSettlementPreparationErrorV1> {
    use AtomicPrivateSettlementPreparationErrorV1 as E;
    let cut = context.context().pool_cut();
    let pool = cut.pool();
    let governance = context.governance();
    let policy = context.policy();
    let leg = manifest.legs.get(usize::from(ordinal)).ok_or(E::Binding)?;
    wallet
        .plaintext
        .validate_preparation_against_proof_intent(manifest)
        .map_err(|_| E::Binding)?;
    context
        .context()
        .verify_intent(manifest, ordinal)
        .map_err(|_| E::Binding)?;
    if manifest.expiry_height != context.expiry_height() {
        return Err(E::Binding);
    }
    // Exact private fit before any nullifier, output, capsule or proof work. Preparation below
    // rewrites only fixed-width fields, so this is the canonical length sealed; the seal
    // requires that equality and the sealer checks the encoded bytes again.
    let plaintext_bytes =
        norito::canonical_frame_len(&wallet.plaintext).map_err(|_| E::Encoding)?;
    check_atomic_private_settlement_capsule_fit_v1(
        ordinal,
        policy.body.capsule_padding,
        plaintext_bytes,
    )?;
    let program_id = atomic_private_settlement_program_id_v1()?;
    let namespace = PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id: pool.pool_id,
            program_id,
        }),
    );
    validate_proof_managed_frontier_v1(
        namespace,
        pool.tree_size,
        pool.leaf,
        &pool.ommers,
        pool.root,
    )?;
    let AtomicPrivateSettlementAuthorizedWalletLegV1 {
        mut plaintext,
        mut inputs,
    } = wallet;
    if plaintext.leg_ordinal != ordinal
        || plaintext.asset_definition_id != governance.body.asset_definition_id
        || plaintext.asset_binding_salt != governance.body.asset_binding_salt
    {
        return Err(E::Binding);
    }
    let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
    // Private construction state only. The fully bound public statement is validated below
    // after its real nullifiers, encrypted outputs, successor root and capsule exist.
    let account_funding = if let Some(batch) = &plaintext.account_batch {
        let opening = plaintext.inputs.first().ok_or(E::Binding)?;
        let temporary =
            crate::privacy_engines::proof_managed_accumulator::private_settlement_funding_path_v1(
                namespace,
                pool.tree_size,
                pool.leaf,
                &pool.ommers,
                pool.root,
                opening.commitment,
            )?;
        if inputs[0].leaf_position != temporary.position
            || inputs[0].authentication_path != temporary.path
        {
            return Err(E::Binding);
        }
        if plaintext.inputs.get(1).is_some_and(|note| note.active) {
            temporary
                .update_prior_path(inputs[1].leaf_position, &mut inputs[1].authentication_path)?;
        }
        Some(
            iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1 {
                batch_digest: Hash::new(
                    batch
                        .authorization_for_pools(manifest.legs.iter().map(|leg|(leg.route,leg.pool_id)))
                        .map_err(|_| E::Binding)?,
                ),
                commitment: opening.commitment,
                retirement_nonce: iroha_data_model::nexus::account_bridge::PrivateSettlementAccountTicketSecretV1::new(
                    zeroize::Zeroizing::new(plaintext.outputs.first().ok_or(E::Binding)?.note.blinding)
                ).map_err(|_|E::Binding)?.retirement_nonce(plaintext.network_id),
                root: temporary.root,
            },
        )
    } else {
        None
    };
    let mut statement = PrivateSettlementProofStatementV1 {
        account_funding,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        profile,
        proof_profile_digest: profile.digest(),
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: ordinal,
        route: leg.route,
        authority_context_height: cut.height(),
        pool_id: pool.pool_id,
        asset_binding_commitment: leg.asset_binding_commitment,
        old_root: pool.root,
        new_root: PrivacyRootV1::new([0; 32]),
        old_epoch: pool.epoch,
        new_epoch: pool.epoch.checked_add(1).ok_or(E::Binding)?,
        nullifiers: Vec::new(),
        output_commitments: Vec::new(),
        encrypted_outputs: Vec::new(),
        audit_plaintext_commitment: Hash::prehashed([0; 32]),
        audit_input_commitment: [0; 32],
        audit_capsule_digest: Hash::prehashed([0; 32]),
        audit_policy_digest: policy.policy_digest,
        audit_key_epoch: policy.body.key_epoch,
        fee_intent_digest: manifest.fee_intent_digest,
        reimbursement_terms_commitment: manifest.reimbursement_terms_commitment,
        reimbursement_leg_ordinal: manifest.reimbursement_leg_ordinal,
        expiry_height: manifest.expiry_height,
    };
    prepare_input_openings_from_bound_context_v1(manifest.into(), ordinal, &mut plaintext.inputs)?;
    for (opening, secret) in plaintext.inputs.iter().zip(&inputs) {
        if derive_note_authority_v1(&secret.spending_secret).map_err(|_| E::Binding)?
            != opening.spending_authority
        {
            return Err(E::Binding);
        }
        let nullifier = derive_note_nullifier_for_namespace_v1(
            pool.pool_id,
            program_id,
            &secret.spending_secret,
            &opening.rho,
            opening.commitment,
        )
        .map_err(|_| E::Binding)?;
        cut.verify_nullifier_absent(nullifier)
            .map_err(|_| E::Binding)?;
        statement.nullifiers.push(nullifier);
    }
    if statement.nullifiers.len() != PRIVATE_SETTLEMENT_INPUT_SLOTS_V1
        || statement.nullifiers[0] == statement.nullifiers[1]
        || plaintext.payer_authorization.body
            != plaintext
                .payer_authorization_body(&statement.nullifiers)
                .map_err(|_| E::Binding)?
    {
        return Err(E::Binding);
    }
    super::super::relation::validate_wallet_authorizations_v1(&plaintext, &statement.nullifiers)?;
    statement.audit_plaintext_commitment = plaintext.commitment().map_err(|_| E::Encoding)?;
    statement.audit_input_commitment =
        atomic_private_settlement_audit_input_commitment_v1(&plaintext.inputs)?;
    let seed = derive_healthy_try_crypto_seed_v1(
        &mut rand::rngs::SysRng,
        b"iroha:private-settlement:wallet-output-nonces:v1",
    )?;
    let mut output_rng = iroha_crypto::rng_from_seed_slice(seed.as_ref());
    statement.encrypted_outputs =
        prepare_outputs_from_bound_context_v1(&mut output_rng, &statement, &mut plaintext.outputs)?;
    statement.output_commitments = plaintext
        .outputs
        .iter()
        .map(|output| output.note.commitment)
        .collect();
    for commitment in &statement.output_commitments {
        cut.verify_output_absent(*commitment)
            .map_err(|_| E::Binding)?;
    }
    let successor = append_proof_managed_commitments_v1(
        namespace,
        pool.tree_size,
        pool.leaf,
        &pool.ommers,
        pool.root,
        &statement.output_commitments,
    )?;
    statement.new_root = successor.root;
    plaintext
        .validate_against_proof_intent(manifest)
        .map_err(|_| E::Binding)?;
    let canonical = Zeroizing::new(norito::encode_canonical(&plaintext).map_err(|_| E::Encoding)?);
    if canonical.len() != plaintext_bytes {
        return Err(E::Binding);
    }
    let capsule = seal_private_settlement_audit_capsule_v1_with_rng(
        &canonical,
        PrivateSettlementAuditAadV1 {
            network_id: manifest.network_id,
            bundle_id: manifest.bundle_id,
            leg_ordinal: ordinal,
            route: leg.route,
            authority_digest: context
                .context()
                .authority()
                .digest()
                .map_err(|_| E::Encoding)?,
            authority_context_height: cut.height(),
            audit_policy_digest: policy.policy_digest,
            audit_key_epoch: policy.body.key_epoch,
            plaintext_commitment: statement.audit_plaintext_commitment,
        },
        policy,
        &mut rand::rngs::SysRng,
    )?;
    drop(canonical);
    statement.audit_capsule_digest = capsule.digest().map_err(|_| E::Encoding)?;
    statement.validate().map_err(|_| E::Binding)?;
    let [first, second] = inputs;
    let witness = AtomicPrivateSettlementProverWitnessV1::new(
        plaintext,
        [
            AtomicPrivateSettlementInputWitnessV1::new(
                first.spending_secret,
                first.leaf_position,
                &first.authentication_path,
            )?,
            AtomicPrivateSettlementInputWitnessV1::new(
                second.spending_secret,
                second.leaf_position,
                &second.authentication_path,
            )?,
        ],
    );
    let proof = super::super::facade::prove_atomic_private_settlement_intent_v1(
        manifest,
        &statement,
        *manifest.network_id.as_genesis_hash().as_ref(),
        cut.height(),
        &witness,
    )?;
    drop(witness);
    Ok(complete_atomic_private_settlement_prepared_leg_v1(
        AtomicPrivateSettlementPreparedProofV1 {
            statement,
            proof,
            audit_capsule: capsule,
        },
    )?)
}

#[cfg(test)]
#[path = "preparation/received_proof.rs"]
mod received_proof;
