//! Fresh beacon fixtures bind short epochs, public catalogs, and original stake ownership.

use super::public_profile_catalog::{profile_lanes, taira_catalog_only};
use color_eyre::eyre::{Result, ensure, eyre};
use iroha_config::profile::Profile;
use iroha_data_model::isi::sccp::InitializeSccpV1;
use iroha_genesis::RawGenesisTransaction;
use norito::json::{self, Value};

/// Preserve every original genesis field except one isolated SCCP initialization batch.
/// The beacon fixtures retain their short epochs; SCCP's protocol floor stays unchanged.
pub(super) fn manifest_value(raw: &RawGenesisTransaction) -> Result<Value> {
    let mut selected = raw.transactions().iter().enumerate().filter(|(_, tx)| {
        tx.instructions()
            .iter()
            .any(|instruction| instruction.as_any().is::<InitializeSccpV1>())
    });
    let (index, transaction) = selected
        .next()
        .ok_or_else(|| eyre!("generated short-epoch source omitted SCCP initialization"))?;
    ensure!(
        selected.next().is_none() && transaction.instructions().len() == 1,
        "short-epoch source must have exactly one isolated SCCP initializer"
    );
    let mut value = json::value::to_value(raw)?;
    let transactions = value
        .get_mut("transactions")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| eyre!("generated short-epoch manifest has no transactions"))?;
    let selected = &transactions[index];
    ensure!(
        selected.get("parameters").is_none()
            && ["topology", "ivm_triggers"].iter().all(|field| {
                selected
                    .get(*field)
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
            }),
        "SCCP initializer must not share authored parameters, topology or triggers"
    );
    transactions.remove(index);
    Ok(value)
}

#[cfg(test)]
fn fixture_manifest() -> RawGenesisTransaction {
    use iroha_data_model::{
        Level, block::consensus::SumeragiGenesisContextParameters,
        crypto_admission_policy::CryptoAdmissionPolicyV1, isi::Log,
    };
    use iroha_model_base::chain::ChainId;
    iroha_genesis::init_instruction_registry();
    let custody = iroha_config::parameters::defaults::governance::bond_escrow_account_id();
    let staking = iroha_genesis::default_staking_policy(
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse()
            .unwrap(),
        custody.clone(),
        custody,
    );
    iroha_genesis::GenesisBuilder::new_without_executor(
        ChainId::from("short-epoch-beacon"),
        ".",
        CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
    )
    .with_staking_policy(staking)
    .unwrap()
    .with_sumeragi_context_parameters(SumeragiGenesisContextParameters::recommended())
    .append_instruction(Log::new(Level::INFO, "retained fixture instruction".into()))
    .build_raw()
    .unwrap()
}

#[test]
fn short_epoch_scope_preserves_all_other_genesis_fields_and_refuses_ambiguous_sources() {
    use iroha_data_model::{Level, isi::Log, sccp::params::SccpParametersV1};
    let before = fixture_manifest();
    assert!(manifest_value(&before).is_err());
    let init = InitializeSccpV1 {
        parameters: SccpParametersV1::taira_default(),
        reset_nonce: [7; 32],
    };
    let source = before.clone().append_instruction_transaction(init).unwrap();
    let selected = manifest_value(&source).unwrap();
    assert_eq!(selected, json::value::to_value(&before).unwrap());
    let authored = RawGenesisTransaction::from_json_slice_at_path(
        &json::to_vec(&selected).unwrap(),
        std::path::Path::new("short-epoch.json"),
    )
    .unwrap();
    assert_eq!(
        authored.effective_parameters().unwrap(),
        before.effective_parameters().unwrap()
    );
    assert!(
        authored
            .instructions()
            .all(|instruction| !instruction.as_any().is::<InitializeSccpV1>())
    );
    let duplicate = source.clone().append_instruction_transaction(init).unwrap();
    assert!(manifest_value(&duplicate).is_err());
    let mut mixed = source.clone();
    let last = mixed.transactions().len() - 1;
    let mut instructions = mixed.transactions()[last].instructions().to_vec();
    instructions.push(Log::new(Level::INFO, "must remain".into()).into());
    mixed
        .replace_instruction_only_transaction(last, vec![instructions])
        .unwrap();
    assert!(manifest_value(&mixed).is_err());
}

/// Author the compiled public catalog while retaining original committees and stake custody.
pub(super) fn retarget_public_catalog(
    raw: &RawGenesisTransaction,
    profile: &Profile,
    routed_authority: &str,
) -> Result<Value> {
    use iroha_data_model::{
        parameter::system::Parameters,
        sumeragi_lanes::{SumeragiLanePolicy, SumeragiLaneRoute},
    };
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    let lanes = profile_lanes(profile)?;
    ensure!(
        lanes == [0, 1, 2, 3].into_iter().collect(),
        "fixture needs the four-lane public profile"
    );
    let derived = profile.derived_config(&profile.derive(4)?);
    let data_spaces = derived["nexus"]["dataspace_catalog"]
        .as_array()
        .ok_or_else(|| eyre!("profile omitted its derived data spaces"))?;
    let catalog = profile.static_config()["nexus"]["lane_catalog"]
        .as_array()
        .ok_or_else(|| eyre!("profile omitted its lanes"))?;
    let mut value = json::value::to_value(raw)?;
    let transactions = value
        .get_mut("transactions")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| eyre!("generated public manifest has no transactions"))?;
    ensure!(
        transactions.len() == raw.transactions().len(),
        "genesis transaction count changed during serialization"
    );
    let mut moved = [0_usize; 2];
    let mut policies = 0;
    for (transaction, original) in transactions.iter_mut().zip(raw.transactions()) {
        let instructions = transaction
            .get_mut("instructions")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| eyre!("generated transaction omitted its instructions"))?;
        ensure!(
            original.instructions().len() == instructions.len(),
            "genesis instruction count changed during serialization"
        );
        let mut kept = Vec::with_capacity(instructions.len());
        for (encoded, typed) in instructions.drain(..).zip(original.instructions()) {
            use iroha_data_model::isi::{ActivatePublicLaneValidator, RegisterPublicLaneValidator};
            use iroha_genesis::genesis_instructions_json::instruction_value;
            let any = typed.as_any();
            // Move the generator's original non-global stake owner to the profile's public lane.
            if let Some(register) = any.downcast_ref::<RegisterPublicLaneValidator>()
                && register.lane_id == LaneId::new(5)
            {
                let mut register = register.clone();
                register.lane_id = LaneId::new(3);
                kept.push(instruction_value(&register.into()));
                moved[0] += 1;
            } else if let Some(activate) = any.downcast_ref::<ActivatePublicLaneValidator>()
                && activate.lane_id == LaneId::new(5)
            {
                let mut activate = activate.clone();
                activate.lane_id = LaneId::new(3);
                kept.push(instruction_value(&activate.into()));
                moved[1] += 1;
            } else if !taira_catalog_only(typed, &lanes) {
                kept.push(encoded);
            }
        }
        *instructions = kept;
        let Some(parameters) = transaction
            .get_mut("parameters")
            .filter(|value| !value.is_null())
        else {
            continue;
        };
        let mut typed: Parameters = json::value::from_value(parameters.clone())?;
        let mut policy = typed
            .custom
            .get(&SumeragiLanePolicy::parameter_id())
            .and_then(SumeragiLanePolicy::from_custom_parameter)
            .ok_or_else(|| eyre!("generated public manifest omitted its native lane policy"))?
            .map_err(|error| eyre!(error))?;
        policies += 1;
        policy
            .fixed
            .retain(|fixed| lanes.contains(&i64::from(fixed.lane.as_u32())));
        ensure!(
            policy.fixed.len() == 3,
            "public profile requires the original three fixed committees"
        );
        for fixed in &mut policy.fixed {
            let lane = catalog
                .iter()
                .find(|lane| lane["index"].as_integer() == Some(i64::from(fixed.lane.as_u32())))
                .ok_or_else(|| eyre!("fixed lane is absent from the compiled catalog"))?;
            let alias = lane["dataspace"]
                .as_str()
                .ok_or_else(|| eyre!("profile lane has no data space"))?;
            let id = data_spaces
                .iter()
                .find(|data_space| data_space["alias"].as_str() == Some(alias))
                .and_then(|data_space| data_space["id"].as_integer())
                .ok_or_else(|| eyre!("profile lane's data space is missing"))?;
            fixed.dataspace = DataSpaceId::new(u64::try_from(id)?);
            ensure!(
                fixed.committee.len() == 4,
                "public fixture requires its original four-seat committees"
            );
        }
        // The old alias routes name the removed Taira catalog. The qualification
        // profile has no account routes; its beacon fixture adds one exact account.
        policy.routes = vec![SumeragiLaneRoute {
            lane: LaneId::new(3),
            account: Some(routed_authority.to_owned()),
            instruction: None,
        }];
        policy.validate()?;
        typed.custom.insert(policy.into_custom_parameter());
        *parameters = json::value::to_value(&typed)?;
    }
    ensure!(
        moved == [4, 4] && policies == 1,
        "public fixture must retain exactly four original non-global validators and one lane policy"
    );
    transactions.retain(|transaction| {
        ["instructions", "topology", "ivm_triggers"]
            .iter()
            .any(|field| {
                transaction
                    .get(*field)
                    .and_then(Value::as_array)
                    .is_some_and(|entries| !entries.is_empty())
            })
            || transaction
                .get("parameters")
                .is_some_and(|parameters| !parameters.is_null())
    });
    Ok(value)
}

#[test]
fn public_catalog_refuses_an_original_without_its_native_lane_policy() {
    let profile = Profile::compiled(iroha_config::profile::ProfileId::SoraNexusV1Qual).unwrap();
    let error =
        retarget_public_catalog(&fixture_manifest(), &profile, "routed-authority").unwrap_err();
    assert!(
        error.to_string().contains("omitted its native lane policy"),
        "{error}"
    );
}
