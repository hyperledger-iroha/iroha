//! Construct authorized inputs for the genuine note funded by the network fixture.
use super::*;
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementInputSecretV1,
    plan_atomic_private_settlement_initial_inputs_v1,
    prepare_atomic_private_settlement_authorization_inputs_v1,
};
use iroha_data_model::nexus::PrivateSettlementProofIntentV1;

pub(super) fn authorize_wallet_leg(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    data: &PrivateSettlementLegPrivateData,
    funding: PrivateSettlementFunding,
) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
    authorize_with_account_leg(intent, ordinal, governance, data, funding, None, None)
}

/// Public one-time destination. Neither private key is needed for output construction.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::NoteAddress")]
pub(super) struct NoteAddress {
    pub(super) view: PrivateSettlementRecipientViewKeyV1,
    pub(super) authority: [u8; 32],
}

pub(super) fn authorize_with_account_leg(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    data: &PrivateSettlementLegPrivateData,
    funding: PrivateSettlementFunding,
    account: Option<(
        &account_payment::Leg,
        &iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
    )>,
    addresses: Option<&[NoteAddress; 3]>,
) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
    let expected = account.map_or(funding.input_commitments[0], |(leg, _)| {
        leg.principal.commitment
    });
    let (plaintext, spending_secrets) = authorize_openings(
        intent,
        ordinal,
        governance,
        data,
        (funding.opening, funding.spending_secret),
        expected,
        account,
        addresses,
    )?;
    let mut inputs = plan_atomic_private_settlement_initial_inputs_v1(
        governance.body.pool_id,
        funding.input_commitments,
        spending_secrets,
    )?;
    if account.is_some() {
        use iroha_core_privacy::privacy_engines::{
            atomic_private_settlement::atomic_private_settlement_program_id_v1,
            proof_managed_accumulator::{
                build_proof_managed_frontier_v1, private_settlement_funding_path_v1,
            },
        };
        use iroha_data_model::privacy::{
            PrivacyNamespaceScopeV1, PrivacyPoolProgramNamespaceV1, PrivacyRuntimeNamespaceV1,
        };
        let ns = PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
                pool_id: governance.body.pool_id,
                program_id: atomic_private_settlement_program_id_v1()?,
            }),
        );
        let mut origin = funding.input_commitments;
        origin.sort_unstable();
        let cut = build_proof_managed_frontier_v1(ns, &origin)?;
        let path = private_settlement_funding_path_v1(
            ns,
            cut.tree_size,
            cut.leaf,
            &cut.ommers,
            cut.root,
            plaintext.inputs[0].commitment,
        )?;
        inputs[0] = AtomicPrivateSettlementInputSecretV1::new(
            spending_secrets[0],
            path.position,
            &path.path,
        )?;
    }
    Ok(AtomicPrivateSettlementAuthorizedWalletLegV1::new(
        plaintext, inputs,
    ))
}

/// Authorize a note from a larger activation tree using its verified inclusion path.
pub(super) fn authorize_funded_leg(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    data: &PrivateSettlementLegPrivateData,
    (opening, spending_secret): (PrivateSettlementAuditNoteOpeningV1, [u8; 32]),
    addresses: Option<&[NoteAddress; 3]>,
    plan_inputs: impl FnOnce([[u8; 32]; 2]) -> Result<[AtomicPrivateSettlementInputSecretV1; 2]>,
) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
    let expected = opening.commitment;
    let (plaintext, spending_secrets) = authorize_openings(
        intent,
        ordinal,
        governance,
        data,
        (opening, spending_secret),
        expected,
        None,
        addresses,
    )?;
    Ok(AtomicPrivateSettlementAuthorizedWalletLegV1::new(
        plaintext,
        plan_inputs(spending_secrets)?,
    ))
}

/// Bind the payer and view keys to the funded note before attaching membership paths.
#[allow(clippy::too_many_arguments)]
fn authorize_openings(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    data: &PrivateSettlementLegPrivateData,
    (opening, spending_secret): (PrivateSettlementAuditNoteOpeningV1, [u8; 32]),
    expected_commitment: PrivacyCommitmentV1,
    account: Option<(
        &account_payment::Leg,
        &iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
    )>,
    addresses: Option<&[NoteAddress; 3]>,
) -> Result<(PrivateSettlementAuditPlaintextV1, [[u8; 32]; 2])> {
    let material = |index, purpose: &[u8]| {
        note_material(
            intent,
            ordinal,
            governance,
            account.map(|(leg, _)| leg),
            addresses,
            index,
            purpose,
        )
    };
    let spending_secrets = [
        spending_secret,
        account
            .and_then(|(leg, _)| leg.fee.as_ref().map(|fee| fee.1))
            .unwrap_or_else(|| material(1, b"input-spending-secret")),
    ];
    let mut input_openings = vec![
        opening,
        note(
            &material,
            b"input-note",
            1,
            false,
            0,
            derive_note_authority_v1(&spending_secrets[1])?,
        ),
    ];
    if let Some((leg, _)) = account
        && let Some((opening, _)) = &leg.fee
    {
        input_openings[1] = opening.clone();
    }
    let nullifiers = prepare_atomic_private_settlement_authorization_inputs_v1(
        intent,
        ordinal as u8,
        &mut input_openings,
        &spending_secrets,
    )?;
    ensure!(
        input_openings[0].commitment == expected_commitment,
        "cold wallet replaced the already funded positive note"
    );
    let plaintext = sign_wallet_leg(
        intent,
        ordinal,
        governance,
        data,
        account,
        addresses,
        input_openings,
        nullifiers,
    )?;
    Ok((plaintext, spending_secrets))
}

fn note_material(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    account: Option<&account_payment::Leg>,
    addresses: Option<&[NoteAddress; 3]>,
    index: usize,
    purpose: &[u8],
) -> [u8; 32] {
    if addresses.is_some() {
        // Fresh nonces, blindings and ephemeral secrets in the reuse journey.
        return rand::random();
    }
    if let Some(leg) = account {
        return leg.material(index, purpose);
    }
    private_settlement_leg_private_material_for_bundle(
        intent.bundle_id,
        governance,
        ordinal,
        index,
        purpose,
    )
}

fn note(
    material: &impl Fn(usize, &[u8]) -> [u8; 32],
    purpose: &[u8],
    index: usize,
    active: bool,
    value: u128,
    spending_authority: [u8; 32],
) -> PrivateSettlementAuditNoteOpeningV1 {
    let field = |offset| material(index * 6 + offset, purpose);
    PrivateSettlementAuditNoteOpeningV1 {
        active,
        // This is private note construction state. The canonical input/output owner
        // replaces the commitment before it can enter a signed body or proof statement.
        commitment: PrivacyCommitmentV1::new([0; 32]),
        value,
        spending_authority,
        rho: field(2),
        blinding: field(3),
        memo_digest: field(4),
        dummy_domain: (!active).then(|| Hash::prehashed(field(5))),
    }
}

/// The controller signs exactly the wallet-selected openings and ordered nullifiers.
/// A received-note payment never calls the funding or membership planner above.
#[allow(clippy::too_many_arguments)]
pub(super) fn sign_wallet_leg(
    intent: &PrivateSettlementProofIntentV1,
    ordinal: usize,
    governance: &PrivateSettlementPoolGovernanceV1,
    data: &PrivateSettlementLegPrivateData,
    account: Option<(
        &account_payment::Leg,
        &iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
    )>,
    addresses: Option<&[NoteAddress; 3]>,
    input_openings: Vec<PrivateSettlementAuditNoteOpeningV1>,
    nullifiers: [PrivacyNullifierV1; 2],
) -> Result<PrivateSettlementAuditPlaintextV1> {
    let material = |index, purpose: &[u8]| {
        note_material(
            intent,
            ordinal,
            governance,
            account.map(|(leg, _)| leg),
            addresses,
            index,
            purpose,
        )
    };
    let payer = AccountId::new(data.payer.public_key().clone());
    let recipient = AccountId::new(data.recipient.public_key().clone());
    let payer_body = PrivateSettlementAuditPayerAuthorizationBodyV1::from_openings(
        intent.network_id,
        intent.bundle_id,
        ordinal as u8,
        governance.body.route,
        &payer,
        intent.expiry_height,
        &input_openings,
        &nullifiers,
    )?;
    let payer_authorization = PrivateSettlementAuditPayerAuthorizationV1::new(
        payer_body.clone(),
        vec![PrivateSettlementAuditPayerSignatureV1::new(
            data.payer.public_key().clone(),
            SignatureOf::try_new(data.payer.private_key(), &payer_body)?,
        )],
        None,
    );
    let reimbursement = if ordinal == usize::from(intent.reimbursement_leg_ordinal) {
        5
    } else {
        0
    };
    let change = if account.is_some() {
        0
    } else {
        input_openings[0]
            .value
            .checked_sub(data.amount)
            .and_then(|value| value.checked_sub(reimbursement))
            .ok_or_else(|| eyre!("payment exceeds its input"))?
    };
    let mut outputs = Vec::with_capacity(3);
    for (index, (signer, active, amount, role)) in [
        (
            &data.recipient,
            true,
            data.amount,
            PrivateSettlementAuditOutputRoleV1::SettlementRecipient,
        ),
        (
            &data.payer,
            change > 0,
            change,
            PrivateSettlementAuditOutputRoleV1::PayerChange,
        ),
        (
            &*ALICE_KEYPAIR,
            reimbursement != 0,
            reimbursement,
            PrivateSettlementAuditOutputRoleV1::SponsorReimbursement,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let address = match addresses {
            Some(keys) => keys[index].clone(),
            None => NoteAddress {
                authority: derive_note_authority_v1(&material(index, b"output-spending-secret"))?,
                view: ivm_private_hybrid_recipient_public_key_v1(&hybrid_view_secret(
                    material(index, b"output-view-secret"),
                    material(index, b"output-view-kem-seed"),
                ))?,
            },
        };
        let mut opening = note(
            &material,
            b"output-note",
            index,
            active,
            amount,
            address.authority,
        );
        if index == 0
            && let Some((leg, _)) = account
        {
            opening.blinding = leg.redeem_blinding;
            opening.spending_authority = leg.retirement_authority(intent.network_id)?;
        }
        let view = address.view.clone();
        let body = PrivateSettlementAuditViewKeyAuthorizationBodyV1::from_output(
            intent.network_id,
            intent.bundle_id,
            ordinal as u8,
            governance.body.route,
            intent.expiry_height,
            &recipient,
            &payer,
            intent.sponsor(),
            index,
            view.clone(),
            &opening,
        )?;
        outputs.push(PrivateSettlementAuditOutputV1 {
            role,
            recipient_view_key: view,
            view_key_authorization: PrivateSettlementAuditViewKeyAuthorizationV1::new(
                body.clone(),
                vec![PrivateSettlementAuditViewKeySignatureV1::new(
                    signer.public_key().clone(),
                    SignatureOf::try_new(signer.private_key(), &body)?,
                )],
                None,
            ),
            encryption_opening: PrivateSettlementAuditEncryptionOpeningV1 {
                ephemeral_secret: material(index, b"output-ephemeral-secret"),
                ml_kem_seed: material(index, b"output-ml-kem-seed"),
            },
            note: opening,
        });
    }
    let plaintext = PrivateSettlementAuditPlaintextV1 {
        account_batch: account.map(|(_, batch)| batch.clone()),
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: intent.network_id,
        bundle_id: intent.bundle_id,
        leg_ordinal: ordinal as u8,
        route: governance.body.route,
        pool_id: governance.body.pool_id,
        payer,
        payer_authorization,
        recipient,
        sponsor: intent.sponsor().clone(),
        asset_definition_id: governance.body.asset_definition_id.clone(),
        asset_binding_salt: governance.body.asset_binding_salt,
        amount: data.amount,
        sponsor_reimbursement_amount: reimbursement,
        fee_intent_digest: intent.fee_intent_digest,
        settlement_expiry_height: intent.expiry_height,
        reimbursement_terms_salt: private_settlement_reimbursement_terms_salt_for_terms(
            intent.network_id,
            intent.authority_context_height,
            intent.expiry_height,
            intent.fee_intent_digest,
            governance,
        ),
        memo: data.memo.clone(),
        policy_references: vec![governance.governance_digest],
        inputs: input_openings,
        outputs,
    };
    Ok(plaintext)
}
