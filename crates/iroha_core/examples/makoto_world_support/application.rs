//! Independently rooted application scope controls for first-height replay.
use super::{Result, hex};
use iroha_crypto::{Algorithm, Hash};
use iroha_data_model::{
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    parameter::{Parameter, Parameters, system::BlockParameter},
    sumeragi_finality::{WorldStateSnapshotV1, world_state_value_hash_v1},
};
use std::{fs, path::Path};

fn save_world(path: &Path, snapshot: &WorldStateSnapshotV1) -> Result<()> {
    fs::create_dir_all(path)?;
    fs::write(
        path.join("opening.nrt"),
        norito::encode_canonical(snapshot)?,
    )?;
    fs::write(path.join("opening.root"), hex(snapshot.root()?.as_ref()))?;
    Ok(())
}

fn save_parameters(
    path: &Path,
    original: &WorldStateSnapshotV1,
    parameters: &Parameters,
) -> Result<()> {
    let mut copy = original.clone();
    copy.entries
        .iter_mut()
        .find(|e| e.field_id == "world.parameters")
        .ok_or("missing Parameters")?
        .value_hash = world_state_value_hash_v1(parameters)?;
    save_world(path, &copy)?;
    fs::write(
        path.join("parameters.bare"),
        norito::codec::encode_adaptive(parameters),
    )?;
    Ok(())
}

pub(super) fn controls(
    out: &Path,
    opening: &WorldStateSnapshotV1,
    params: &Parameters,
) -> Result<()> {
    let out = out.join("application-controls");
    for (label, algorithms, expected) in [
        ("ed-only", vec![Algorithm::Ed25519], true),
        ("mixed", Algorithm::ALL.to_vec(), true),
        ("without-ed", vec![Algorithm::BlsNormal], false),
    ] {
        let registry = CryptoAdmissionPolicyV1::new(algorithms)?;
        assert_eq!(registry.allows(Algorithm::Ed25519), expected);
        let mut candidate = params.clone();
        candidate.set_parameter(registry.into_parameter()?);
        save_parameters(&out.join(label), opening, &candidate)?;
    }

    // A valid alternative capacity profile still falls outside the signed ordinary subset.
    let mut candidate = params.clone();
    let mut policy = params.block().execution_output();
    assert!(policy.validate().is_ok());
    policy.max_output_bytes -= 1;
    policy.validate()?;
    candidate.set_parameter(Parameter::Block(BlockParameter::ExecutionOutput(policy)));
    save_parameters(&out.join("other-output-policy"), opening, &candidate)?;

    let mut candidate = opening.clone();
    let checkpoint = candidate
        .entries
        .iter_mut()
        .find(|e| e.field_id == "world.musubi_resolver_index_checkpoints")
        .ok_or("missing original Musubi genesis checkpoint")?;
    checkpoint.value_hash = Hash::new(b"different Musubi finalization");
    save_world(&out.join("musubi"), &candidate)?;

    let mut candidate = opening.clone();
    let mut extra = candidate
        .entries
        .iter()
        .find(|e| e.field_id == "world.asset_definitions")
        .ok_or("missing original asset definition")?
        .clone();
    extra.key_hash = Some(Hash::new(b"another asset definition"));
    candidate.entries.push(extra);
    candidate
        .entries
        .sort_by_key(|e| (e.field_id.clone(), e.kind, e.key_hash));
    save_world(&out.join("unopened-definition"), &candidate)
}

pub(super) fn parent_services(
    out: &Path,
    chain: &mut iroha_core::sumeragi::test_chain::CertifiedTestChain,
    proposal: &iroha_data_model::block::SignedBlock,
) -> Result<()> {
    use iroha_core::sumeragi::{payload, test_chain::Signers};
    use iroha_data_model::consensus::NposParentServiceCommitQc;
    use iroha_sumeragi::{message::Qc, types::Hash32};

    let effects = proposal
        .npos_consensus_effects()
        .ok_or("missing parent service original")?;
    let original: Qc = norito::decode_canonical(
        effects
            .parent_service_commit_qc
            .as_deref()
            .ok_or("missing parent QC")?,
    )?;
    let mut other = chain.commit_qc_at_view(
        original.height,
        original.view,
        original.block_hash,
        original.result,
        Signers::LastThree,
    );
    if other.signers == original.signers {
        other = chain.commit_qc_at_view(
            original.height,
            original.view,
            original.block_hash,
            original.result,
            Signers::Quorum,
        );
    }
    assert_ne!(other.signers, original.signers);
    let wrong = chain.commit_qc_at_view(
        original.height,
        original.view,
        original.block_hash,
        Hash32([0x83; 32]),
        Signers::Quorum,
    );
    let foreign = chain.commit_qc_at_view(
        original.height,
        original.view,
        Hash32([0x61; 32]),
        original.result,
        Signers::Quorum,
    );
    let small = chain.commit_qc_at_view(
        original.height,
        original.view,
        original.block_hash,
        original.result,
        Signers::BelowQuorum,
    );
    for (name, cert, valid) in [
        ("other-parent-quorum", Some(other), true),
        ("wrong-parent-result", Some(wrong), false),
        ("wrong-parent-block", Some(foreign), false),
        ("small-parent-quorum", Some(small), false),
        ("missing-parent-service", None, false),
    ] {
        let mut changed = proposal.clone();
        let next = if let Some(qc) = cert {
            let mut value = effects.clone();
            value.parent_service_commit_qc = Some(NposParentServiceCommitQc::from_untrusted(
                norito::encode_canonical(&qc)?,
            ));
            Some(value)
        } else {
            None
        };
        changed.set_npos_consensus_effects(next);
        fs::write(out.join(format!("{name}.nrt")), payload::encode(&changed)?)?;
        match chain.begin_proposal(changed, Default::default()) {
            Ok(executed) if valid => fs::write(
                out.join(format!("{name}.result")),
                hex(&executed.result().0),
            )?,
            Err(reason) if !valid && reason.contains("Ok(Some(Invalid))") => {
                fs::write(out.join(format!("{name}.txt")), reason)?;
            }
            Ok(_) => return Err(format!("stock accepted invalid {name}").into()),
            Err(err) => return Err(format!("stock rejected {name}: {err}").into()),
        }
    }
    Ok(())
}

/// Observe a real committee transition. The dev fixture installs a proved DKG
/// prestate at H8, then executes its certified H9 pulse and H10 election.
pub(super) fn epoch_window(out: &Path) -> Result<()> {
    use iroha_core::sumeragi::test_chain::CertifiedTestChain;
    use iroha_data_model::sumeragi_finality::ScheduledSlot;
    let mut chain = CertifiedTestChain::npos_boundary_fixture();
    assert_eq!(chain.height(), 9);
    chain.commit(Vec::new());
    let mut rows = Vec::new();
    for height in [8, 9, 10] {
        let block = chain.committed(height);
        let effect = &block.commitment().schedule;
        let current = &effect.current;
        let ordinary = |slot: &ScheduledSlot| matches!(slot, ScheduledSlot::Ready(next) if next.epoch == *current);
        let canonical =
            effect.boundary.is_none() && ordinary(&effect.next) && ordinary(&effect.after_next);
        rows.push(norito::json!({"height":height,"last":(current.authorization.last_height),"ordinary":canonical,
                                 "boundary":(effect.boundary.is_some()), "pending":(matches!(&effect.after_next, ScheduledSlot::PendingBoundary { .. }))}));
        fs::write(
            out.join(format!("schedule-{height}.nrt")),
            norito::encode_canonical(effect)?,
        )?;
    }
    fs::write(
        out.join("genesis.wire"),
        chain.genesis().canonical_wire()?.into_vec(),
    )?;
    fs::write(
        out.join("epoch-window.json"),
        norito::json::to_string(&rows)?,
    )?;
    Ok(())
}
