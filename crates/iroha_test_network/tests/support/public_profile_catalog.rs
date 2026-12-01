//! Typed ownership of instructions in Kagami's Taira catalog and the compiled public profile.

use std::collections::BTreeSet;

use color_eyre::eyre::{Result, eyre};
use iroha_config::profile::Profile;
use iroha_data_model::{
    Identifiable as _,
    isi::{
        ActivatePublicLaneValidator, InstructionBox, MintBox, RegisterBox,
        RegisterPublicLaneValidator, SetAssetDefinitionAlias,
    },
};

/// Lane indices the profile's baseline catalog defines.
pub(super) fn profile_lanes(profile: &Profile) -> Result<BTreeSet<i64>> {
    profile
        .static_config()
        .get("nexus")
        .and_then(|nexus| nexus.get("lane_catalog"))
        .and_then(toml::Value::as_array)
        .ok_or_else(|| eyre!("profile has no lane catalog"))?
        .iter()
        .map(|lane| {
            lane.get("index")
                .and_then(toml::Value::as_integer)
                .ok_or_else(|| eyre!("lane without index"))
        })
        .collect()
}

/// Whether an original, typed genesis operation belongs to the excluded Taira catalog.
pub(super) fn taira_catalog_only(instruction: &InstructionBox, lanes: &BTreeSet<i64>) -> bool {
    const DIGITAL_SHEKEL: &str = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv";
    let any = instruction.as_any();
    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        return match register {
            RegisterBox::Domain(domain) => domain.object().id().to_string() == "boi.is",
            RegisterBox::AssetDefinition(asset) => {
                asset.object().id().to_string() == DIGITAL_SHEKEL
            }
            _ => false,
        };
    }
    if let Some(MintBox::Asset(mint)) = any.downcast_ref::<MintBox>() {
        return mint.destination().definition().to_string() == DIGITAL_SHEKEL;
    }
    if let Some(alias) = any.downcast_ref::<SetAssetDefinitionAlias>() {
        return alias.asset_definition_id().to_string() == DIGITAL_SHEKEL;
    }
    let lane = any
        .downcast_ref::<RegisterPublicLaneValidator>()
        .map(|register| register.lane_id)
        .or_else(|| {
            any.downcast_ref::<ActivatePublicLaneValidator>()
                .map(|activate| activate.lane_id)
        });
    lane.is_some_and(|lane| !lanes.contains(&i64::from(lane.as_u32())))
}

#[test]
fn qualification_catalog_keeps_public_members_and_unrelated_instructions() {
    use iroha_config::profile::ProfileId;
    use iroha_data_model::{
        Level,
        asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
        domain::Domain,
        isi::{Log, Mint, Register},
        nexus::PublicLaneMonetaryPlanV1,
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata, peer::PeerId, topology::LaneId};
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    let profile = Profile::compiled(ProfileId::SoraNexusV1Qual).unwrap();
    let lanes = profile_lanes(&profile).unwrap();
    assert_eq!(lanes, [0, 1, 2, 3].into_iter().collect());
    let shekel: AssetDefinitionId = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv".parse().unwrap();
    let xor: AssetDefinitionId = "6TEAJqbb8oEPmLncoNiMRbLEK6tw".parse().unwrap();
    for (asset, omitted) in [(shekel, true), (xor.clone(), false)] {
        let register = Register::asset_definition(AssetDefinition::numeric(
            asset.clone(),
            "fixture",
            AssetBalancePolicy::Global,
            None,
        ));
        let mint = Mint::asset_quantity(1_u32, AssetId::new(asset.clone(), ALICE_ID.clone()));
        let alias = SetAssetDefinitionAlias::bind(asset, "ds#boi.is".parse().unwrap(), None);
        for instruction in [register.into(), mint.into(), alias.into()] {
            assert_eq!(taira_catalog_only(&instruction, &lanes), omitted);
        }
    }
    for (domain, omitted) in [("boi.is", true), ("boi.universal", false)] {
        let domain = Register::domain(Domain::new(
            DomainId::parse_fully_qualified(domain).unwrap(),
        ));
        assert_eq!(taira_catalog_only(&domain.into(), &lanes), omitted);
    }
    for (id, omitted) in [(3, false), (4, true), (6, true)] {
        let lane = LaneId::new(id);
        let activate = ActivatePublicLaneValidator::new(lane, ALICE_ID.clone());
        let register = RegisterPublicLaneValidator::new(
            lane,
            ALICE_ID.clone(),
            PeerId::new(iroha_test_samples::ALICE_KEYPAIR.public_key().clone()),
            ALICE_ID.clone(),
            1_u32.into(),
            Metadata::default(),
            PublicLaneMonetaryPlanV1::genesis_registration(
                AssetId::new(xor.clone(), ALICE_ID.clone()),
                AssetId::new(xor.clone(), BOB_ID.clone()),
                1_u32.into(),
            ),
        );
        for instruction in [activate.into(), register.into()] {
            assert_eq!(taira_catalog_only(&instruction, &lanes), omitted);
        }
    }
    for text in ["boi.is", "7ZepsJTHCVLKsrFFNZGSRGZgvBhv"] {
        assert!(!taira_catalog_only(
            &Log::new(Level::INFO, text.to_owned()).into(),
            &lanes
        ));
    }
}
