//! Project typed Kagami genesis operations onto the compiled profile's data spaces and lanes.

use std::collections::{BTreeMap, BTreeSet};

use color_eyre::eyre::{Result, ensure, eyre};
use iroha_config::profile::Profile;
use iroha_data_model::{
    Identifiable as _,
    asset::{AssetBalanceScope, AssetDefinitionId},
    isi::{
        ActivatePublicLaneValidator, InstructionBox, MintBox, RegisterBox,
        RegisterDataspaceAssetDefinition, RegisterPublicLaneValidator, SetAssetDefinitionAlias,
    },
};
use iroha_model_base::topology::DataSpaceId;

pub(super) struct ProfileCatalog {
    spaces: BTreeMap<String, DataSpaceId>,
    lanes: BTreeSet<i64>,
    omitted_assets: BTreeSet<AssetDefinitionId>,
}

impl ProfileCatalog {
    /// A registration and its alias or mint can appear in different transactions.
    /// Resolve the complete typed manifest before selecting any instruction.
    pub(super) fn new<'i>(
        profile: &Profile,
        instructions: impl IntoIterator<Item = &'i InstructionBox>,
    ) -> Result<Self> {
        let mut spaces = BTreeMap::new();
        let derived = profile.derived_config(&profile.derive(super::PEERS)?);
        let entries = derived
            .get("nexus")
            .and_then(|nexus| nexus.get("dataspace_catalog"))
            .and_then(toml::Value::as_array)
            .ok_or_else(|| eyre!("profile has no data space catalog"))?;
        for entry in entries {
            let alias = entry
                .get("alias")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| eyre!("data space without alias"))?;
            let id = entry
                .get("id")
                .and_then(toml::Value::as_integer)
                .ok_or_else(|| eyre!("data space without numeric id"))?;
            spaces.insert(alias.to_owned(), DataSpaceId::new(u64::try_from(id)?));
        }
        ensure!(!spaces.is_empty(), "profile has no data space catalog");
        let lanes = profile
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
            .collect::<Result<_>>()?;

        // Explicit ownership wins. For unowned fixture assets, keep the definition
        // if any label belongs to this profile, or if there are no labels at all.
        let mut homes = BTreeMap::new();
        let mut labels = BTreeMap::new();
        for instruction in instructions {
            let any = instruction.as_any();
            if let Some(RegisterBox::AssetDefinition(register)) = any.downcast_ref::<RegisterBox>()
            {
                let asset = register.object();
                let keep = asset
                    .owning_domain
                    .as_ref()
                    .map(|domain| spaces.contains_key(domain.dataspace().as_ref()));
                homes.insert(asset.id(), keep);
                if let Some(alias) = &asset.alias {
                    *labels.entry(asset.id()).or_insert(false) |=
                        spaces.contains_key(alias.dataspace_segment());
                }
            } else if let Some(register) = any.downcast_ref::<RegisterDataspaceAssetDefinition>() {
                let keep = spaces.values().any(|id| *id == register.dataspace_id);
                homes.insert(register.object.id(), Some(keep));
            } else if let Some(binding) = any.downcast_ref::<SetAssetDefinitionAlias>()
                && let Some(alias) = binding.alias.as_ref()
            {
                *labels.entry(binding.asset_definition_id()).or_insert(false) |=
                    spaces.contains_key(alias.dataspace_segment());
            }
        }
        let omitted_assets = homes
            .into_iter()
            .filter_map(|(id, home)| {
                let keep = home.or_else(|| labels.get(id).copied()).unwrap_or(true);
                (!keep).then(|| id.clone())
            })
            .collect();
        Ok(Self {
            spaces,
            lanes,
            omitted_assets,
        })
    }

    /// Keep unrelated instructions even when their text mentions an excluded object.
    pub(super) fn excludes(&self, instruction: &InstructionBox) -> bool {
        let any = instruction.as_any();
        if let Some(register) = any.downcast_ref::<RegisterBox>() {
            return match register {
                RegisterBox::Domain(domain) => !self
                    .spaces
                    .contains_key(domain.object().id().dataspace().as_ref()),
                RegisterBox::AssetDefinition(asset) => {
                    self.omitted_assets.contains(asset.object().id())
                }
                _ => false,
            };
        }
        if let Some(register) = any.downcast_ref::<RegisterDataspaceAssetDefinition>() {
            return self.omitted_assets.contains(register.object.id());
        }
        if let Some(MintBox::Asset(mint)) = any.downcast_ref::<MintBox>() {
            let target = mint.destination();
            return self.omitted_assets.contains(target.definition())
                || matches!(target.scope(), AssetBalanceScope::Dataspace(id) if !self.spaces.values().any(|space| space == id));
        }
        if let Some(binding) = any.downcast_ref::<SetAssetDefinitionAlias>() {
            return self.omitted_assets.contains(binding.asset_definition_id())
                || binding
                    .alias
                    .as_ref()
                    .is_some_and(|alias| !self.spaces.contains_key(alias.dataspace_segment()));
        }
        let lane = any
            .downcast_ref::<RegisterPublicLaneValidator>()
            .map(|register| register.lane_id)
            .or_else(|| {
                any.downcast_ref::<ActivatePublicLaneValidator>()
                    .map(|activate| activate.lane_id)
            });
        lane.is_some_and(|lane| !self.lanes.contains(&i64::from(lane.as_u32())))
    }
}

#[test]
fn qualification_catalog_keeps_public_members_and_unrelated_instructions() {
    use iroha_config::profile::ProfileId;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Level,
        account::AccountId,
        asset::{AssetBalancePolicy, AssetDefinition, AssetId},
        domain::Domain,
        isi::{Log, Mint, Register},
        nexus::PublicLaneMonetaryPlanV1,
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata, peer::PeerId, topology::LaneId};

    let profile = Profile::compiled(ProfileId::SoraNexusV1Qual).unwrap();
    let key = KeyPair::from_seed(vec![17; 32], Algorithm::Ed25519);
    let alice = AccountId::new(key.public_key().clone());
    let bob = AccountId::new(
        KeyPair::from_seed(vec![18; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let domain = |space| DomainId::try_new("bank", space).unwrap();
    let asset = |name: &str| {
        AssetDefinitionId::derive_from_components(domain("universal"), name.parse().unwrap())
    };
    let public = asset("public");
    let external = asset("external");
    let inline = asset("inline");
    let shared = asset("shared");
    let owned = asset("owned");
    let local = asset("local");
    let remote = asset("remote");
    let mut cases: Vec<(InstructionBox, bool)> = Vec::new();
    let mut labeled =
        AssetDefinition::numeric(inline.clone(), "inline", AssetBalancePolicy::Global, None);
    labeled.alias = Some("inline#lab".parse().unwrap());
    cases.push((Register::asset_definition(labeled).into(), true));
    for (id, omitted, owner) in [
        (&public, false, None),
        (&external, true, None),
        (&shared, false, None),
        (&owned, true, Some(domain("lab"))),
    ] {
        let register = Register::asset_definition(AssetDefinition::numeric(
            id.clone(),
            "fixture",
            AssetBalancePolicy::Global,
            owner,
        ));
        cases.push((register.into(), omitted));
    }
    for (id, space, omitted) in [(&local, 12, false), (&remote, u64::MAX, true)] {
        let object =
            AssetDefinition::numeric(id.clone(), "fixture", AssetBalancePolicy::Global, None);
        let register =
            RegisterDataspaceAssetDefinition::new(DataSpaceId::new(space), object).unwrap();
        cases.push((register.into(), omitted));
    }
    for (id, omitted) in [
        (&public, false),
        (&external, true),
        (&inline, true),
        (&shared, false),
        (&owned, true),
        (&local, false),
        (&remote, true),
    ] {
        let mint = Mint::asset_quantity(1_u32, AssetId::new(id.clone(), alice.clone()));
        cases.push((mint.into(), omitted));
    }
    for (id, alias, omitted) in [
        (&external, "external#bank.lab", true),
        (&shared, "shared#lab", true),
        (&shared, "shared#universal", false),
        (&owned, "owned#nexus", true),
        (&local, "local#lab", true),
        (&remote, "remote#universal", true),
    ] {
        let binding = SetAssetDefinitionAlias::bind(id.clone(), alias.parse().unwrap(), None);
        cases.push((binding.into(), omitted));
    }
    cases.push((
        SetAssetDefinitionAlias::clear(external.clone()).into(),
        true,
    ));
    cases.push((SetAssetDefinitionAlias::clear(public.clone()).into(), false));
    for (space, omitted) in [(12, false), (u64::MAX, true)] {
        let destination = AssetId::with_scope(
            public.clone(),
            alice.clone(),
            AssetBalanceScope::Dataspace(DataSpaceId::new(space)),
        );
        cases.push((Mint::asset_quantity(1_u32, destination).into(), omitted));
    }
    for (space, omitted) in [("lab", true), ("universal", false), ("nexus", false)] {
        cases.push((Register::domain(Domain::new(domain(space))).into(), omitted));
    }
    for (id, omitted) in [(3, false), (4, true), (6, true)] {
        let lane = LaneId::new(id);
        let activate = ActivatePublicLaneValidator::new(lane, alice.clone());
        let register = RegisterPublicLaneValidator::new(
            lane,
            alice.clone(),
            PeerId::new(key.public_key().clone()),
            alice.clone(),
            1_u32.into(),
            Metadata::default(),
            PublicLaneMonetaryPlanV1::genesis_registration(
                AssetId::new(public.clone(), alice.clone()),
                AssetId::new(public.clone(), bob.clone()),
                1_u32.into(),
            ),
        );
        for instruction in [activate.into(), register.into()] {
            cases.push((instruction, omitted));
        }
    }
    for text in ["bank.lab".to_owned(), external.to_string()] {
        cases.push((Log::new(Level::INFO, text).into(), false));
    }
    for reverse in [false, true] {
        if reverse {
            cases.reverse();
        }
        let catalog = ProfileCatalog::new(&profile, cases.iter().map(|(op, _)| op)).unwrap();
        assert_eq!(catalog.lanes, [0, 1, 2, 3].into_iter().collect());
        for (op, omitted) in &cases {
            assert_eq!(catalog.excludes(op), *omitted, "{op:?}");
        }
    }
}
