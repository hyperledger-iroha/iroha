//! Owner-authorized registration and compact parent anchoring of the sponsored child history.

use super::*;
use iroha_data_model::{
    isi::{
        SetParameter,
        private_dataspace::{AnchorPrivateDataspace, RegisterPrivateDataspace},
    },
    private_dataspace::{
        PrivateDataspaceAdmissionPolicy, PrivateDataspaceAnchorOutcome,
        PrivateDataspaceAnchorState, PrivateDataspaceRecord, PrivateDataspaceRegistration,
    },
    sumeragi_finality::authenticated_genesis,
};

pub(super) fn builder() -> Result<NetworkBuilder> {
    let admission = PrivateDataspaceAdmissionPolicy {
        max_registered_roots: 1,
        max_roots_per_owner: 1,
    };
    // Keep the child out of Global's physical catalog. Its owner buys the SNS lease
    // in an ordinary transaction after signed Global genesis.
    Ok(NetworkBuilder::new()
        .with_base_seed("sponsor-parent")
        .with_peers(4)
        .with_permissioned_consensus()
        .with_block_cadence(Duration::from_secs(1))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            admission.into_custom_parameter()?,
        ))))
}

// Track the owner's exact signed carrier and the complete expected final write at that
// height. A successful submission or a status response cannot confirm attachment.
struct Receipt {
    hash: HashOf<SignedTransaction>,
    record: Option<PrivateDataspaceRecord>,
}

fn submit_paid(
    global: &Network,
    owner: &Client,
    history: &mut BTreeMap<u64, Receipt>,
    instruction: impl Into<InstructionBox>,
    record: Option<PrivateDataspaceRecord>,
) -> Result<()> {
    let hash = owner.submit(instruction.into(), fee())?;
    let height = applied_on_every_validator(global, hash)?;
    ensure!(height == u64::try_from(history.len())? + 2);
    history.insert(height, Receipt { hash, record });
    Ok(())
}

// Verify each node's own original record write against its independently verified
// Global result. Child identifiers, the ownership generation and the full cursor
// (including the child execution result) must all match the local verification.
fn audit_parent(global: &Network, history: &BTreeMap<u64, Receipt>) -> Result<(Hash, Quantity)> {
    let tip = *history
        .last_key_value()
        .ok_or_else(|| eyre!("no paid anchors"))?
        .0;
    let verifier = child_verifier(global)?;
    ensure!(verifier.root_scope() == SumeragiRootScope::Global);
    let mut agreed = None;
    for peer in global.validators() {
        let client = peer.client();
        ensure!(harness::tip(&client)? == tip);
        let mut verifier = verifier.clone();
        let mut total = Quantity::zero();
        let mut end = None;
        for height in 1..=tip {
            let proof = client
                .client()
                .get_sumeragi_finality_proof(height.try_into()?, SumeragiRootScope::Global)?;
            let block = verifier.verify(&proof)?;
            end = Some(block.context_id());
            if height == 1 {
                continue;
            }
            let expected = &history[&height];
            let mut inputs = block.block().network_entrypoints();
            let Some(TransactionEntrypoint::External(signed)) = inputs.next() else {
                return Err(eyre!("no owner transaction at parent height {height}"));
            };
            ensure!(
                inputs.next().is_none()
                    && signed.hash() == expected.hash
                    && signed.authority() == &*BOB_ID
                    && signed.fee_payment_intent().sponsor_program().is_none()
            );
            let original = paid_execution::evidence(block.block(), 0)?;
            block.verify_transaction_execution(&global.network_id(), &original)?;
            let result = original.output.result();
            ensure!(result.is_ok());
            let fee = result
                .nexus_fee_receipt()
                .ok_or_else(|| eyre!("missing parent fee at {height}"))?;
            fee.validate_for_network_input(&original.entrypoint, height)
                .map_err(|e| eyre!(e))?;
            ensure!(
                fee.fee_asset_id == currency()
                    && fee.dataspace_id == DataSpaceId::UNIVERSAL
                    && fee.settlement == NexusFeeSettlementV1::Burn
                    && fee.debit_source == FeeDebitSource::Account(BOB_ID.clone())
                    && !fee.fee_amount.is_zero()
            );
            total = total.checked_add(&fee.fee_amount)?;
            if let Some(expected) = &expected.record {
                let proof = client
                    .client()
                    .get_private_dataspace_record_proof(home(), height.try_into()?)?;
                proof.verify(home(), &block)?;
                ensure!(&proof.record == expected, "wrong parent record at {height}");
                ensure!(proof.verify(DataSpaceId::UNIVERSAL, &block).is_err());
            }
        }
        let cut = (end.ok_or_else(|| eyre!("missing parent tip"))?, total);
        ensure!(agreed.get_or_insert_with(|| cut.clone()) == &cut);
    }
    agreed.ok_or_else(|| eyre!("no validator supplied parent evidence"))
}

pub(super) fn qualify(
    global: &Network,
    runtime: &tokio::runtime::Runtime,
    child: &Network,
    paid: &ChildAudit,
) -> Result<()> {
    let parent_keys = iroha_genesis::signed_genesis_validator_pops(&global.genesis().0)?;
    let child_keys = iroha_genesis::signed_genesis_validator_pops(&child.genesis().0)?;
    ensure!(
        parent_keys.len() == 4
            && child_keys.len() == 4
            && child_keys.keys().all(|key| !parent_keys.contains_key(key)),
        "parent and child require independent four-validator committees"
    );
    let scope = SumeragiRootScope::Dataspace {
        parent_network_id: global.network_id(),
        dataspace_id: home(),
    };
    let (epoch, signed_scope) = authenticated_genesis(&child.genesis().0)?.into_parts();
    let (genesis, successors) = paid
        .decisions
        .split_first()
        .ok_or_else(|| eyre!("no child decisions"))?;
    ensure!(signed_scope == scope && !successors.is_empty());
    let local = child.client();
    let registration = PrivateDataspaceRegistration::new(
        scope,
        child.chain_id(),
        child.network_id(),
        genesis.result,
        epoch,
    )?;
    // Never let the listener select the child authority or genesis result.
    ensure!(registration.genesis_cursor == *genesis);
    ensure!(local.client().get_private_root_registration(scope)? == registration);
    let mut record = PrivateDataspaceRecord {
        dataspace_id: home(),
        alias: LABEL.into(),
        owner: BOB_ID.clone(),
        ownership_generation: 1,
        anchor: PrivateDataspaceAnchorState::from_authorized_registration(registration.clone())?,
    };
    let owner = global.validators()[0].client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
    let mut history = BTreeMap::new();
    submit_paid(
        global,
        &owner,
        &mut history,
        iroha_test_network::dataspace_setup_instruction(LABEL, home(), &BOB_ID)?,
        None,
    )
    .wrap_err("pay for the parent's data space lease")?;
    submit_paid(
        global,
        &owner,
        &mut history,
        RegisterPrivateDataspace {
            alias: record.alias.clone(),
            expected_ownership_generation: record.ownership_generation,
            registration: norito::encode_canonical(&registration)?,
        },
        Some(record.clone()),
    )
    .wrap_err("register the exact signed child on Global")?;
    eprintln!(
        "registered private sponsor child {} on parent {}",
        child.network_id(),
        global.network_id()
    );

    // Compare each public certificate to the execution result and core header
    // independently audited on every child validator before and after restart.
    for decision in successors {
        let height = decision.height;
        let anchor = local
            .client()
            .get_private_root_anchor(scope, height.try_into()?)
            .wrap_err_with(|| format!("compact child export at {height}"))?;
        ensure!(record.anchor.apply(&anchor)? == PrivateDataspaceAnchorOutcome::Advanced);
        ensure!(
            record.anchor.cursor() == *decision,
            "anchor disagrees with sponsored execution at {height}"
        );
        submit_paid(
            global,
            &owner,
            &mut history,
            AnchorPrivateDataspace {
                dataspace_id: home(),
                anchor: norito::encode_canonical(&anchor)?,
            },
            Some(record.clone()),
        )
        .wrap_err_with(|| format!("anchor private sponsor child height {height}"))?;
    }
    let parent_tip = *history.last_key_value().expect("registered child").0;
    let before = audit_parent(global, &history)?;
    restart(global, runtime, parent_tip)?;
    ensure!(audit_parent(global, &history)? == before);
    eprintln!(
        "all four Global validators authenticated and recovered sponsored child {} {} at parent {parent_tip} {}, owner-paid burn {}",
        record.anchor.cursor().height,
        paid.context,
        before.0,
        before.1
    );
    Ok(())
}
