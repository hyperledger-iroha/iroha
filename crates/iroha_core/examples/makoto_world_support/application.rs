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
