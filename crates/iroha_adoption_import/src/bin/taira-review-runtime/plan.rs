//! Compare the compiled keyed release to the pinned historical deployment.
//! No selection, qualification, activation or vote is installed by this reader.
use std::collections::{BTreeMap, BTreeSet};

use iroha_core::runtime::{
    attestation::{ReleaseSupport, release_support_with_definitions},
    keyed_state, release_catalog,
};
use iroha_data_model::runtime::{
    definition::{
        DefinitionDescriptorV1, DefinitionId, RestrictionEntryV1, RestrictionV1, RootSelectionV1,
    },
    lifecycle::{ChangeSetV1, RestrictionKindV1, RootScopeV1, SelectionTransitionV1 as Step},
};
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use sha2::{Digest, Sha256};

#[path = "candidate.rs"]
mod candidate;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Definitions = BTreeMap<DefinitionId, DefinitionDescriptorV1>;

// These are public runtime fingerprints only, derived from the four-attestation
// source. Pin the complete comparison, including *inactive* publications. A new
// selection or publication set requires a separate review.
const REVIEW: &str = "bba8c4b8c1b71814573e50c389a78547c71073e76b1939d87c50c8b12d466278";
const HISTORICAL: &str = "9bf8fac0b7a08b606c386200bfa044b775f87f35457820500f02dd7af4b293ca";

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Impact {
    kind: String,
    names: Vec<String>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Context {
    selection_sha256: String,
    restrictions: usize,
    closures: usize,
    published: Vec<String>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Inventory {
    active: Vec<String>,
    installed_storage: Vec<String>,
    kernel: Vec<String>,
    services_profile: Vec<String>,
    commitment_profile: Vec<String>,
    interfaces: BTreeMap<String, String>,
    impact: BTreeMap<String, Impact>,
    support: Context,
}

fn sha(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn pin(id: &DefinitionId) -> String {
    sha(hex::encode(id.0))
}
fn pins(ids: &[DefinitionId]) -> BTreeSet<String> {
    ids.iter().map(pin).collect()
}
fn sorted(items: &[String]) -> bool {
    items.is_sorted_by(|a, b| a < b)
}

impl Inventory {
    // Reconstruct the same public inventory in the private rehearsal. No
    // descriptor body, user key, or private storage name enters its report.
    fn from_authenticated(old: &RootSelectionV1, published: &Definitions) -> Result<Vec<u8>> {
        let mut interfaces = BTreeMap::new();
        let mut impact = BTreeMap::new();
        let mut groups = BTreeMap::<DefinitionId, Vec<String>>::new();
        for binding in &old.bindings {
            let name = sha(&binding.wire_id);
            if interfaces
                .insert(name.clone(), pin(&binding.interface))
                .is_some()
            {
                return Err("duplicate wire".into());
            }
            groups.entry(binding.implementation).or_default().push(name);
        }
        for (id, mut names) in groups {
            names.sort_unstable();
            impact.insert(
                pin(&id),
                Impact {
                    kind: "Implementation".into(),
                    names,
                },
            );
        }
        for id in iroha_core::runtime::attestation::active_host_profiles(old, published) {
            impact.insert(
                pin(&id),
                Impact {
                    kind: "HostProfile".into(),
                    names: vec![],
                },
            );
        }
        let canonical = json::to_json_bounded(&json::to_value(old)?, 4 << 20)?;
        let mut definitions: Vec<_> = published.keys().map(pin).collect();
        definitions.sort_unstable();
        let projection = Self {
            active: pins(&old.active).into_iter().collect(),
            installed_storage: pins(&old.installed_storage).into_iter().collect(),
            kernel: vec![pin(&old.kernel)],
            services_profile: vec![pin(&old.services_profile)],
            commitment_profile: vec![pin(&old.commitment_profile)],
            interfaces,
            impact,
            support: Context {
                selection_sha256: sha(canonical),
                restrictions: old.restrictions.len(),
                closures: old.completion_closures.len(),
                published: definitions,
            },
        };
        Ok(json::to_json_bounded(&json::to_value(&projection)?, 1 << 20)?.into_bytes())
    }

    fn parse(raw: &[u8]) -> Result<Self> {
        if sha(raw) != REVIEW {
            return Err("unreviewed Taira inventory".into());
        }
        let inventory: Self = json::from_str(std::str::from_utf8(raw)?)?;
        if inventory.support.selection_sha256 != HISTORICAL
            || inventory.support.closures != 0
            || inventory.support.restrictions != 0
            || inventory.support.published.len() != 1241
            || inventory.active.len() != 530
            || inventory.installed_storage.len() != 276
            || inventory.interfaces.len() != 416
            || inventory.impact.len() != 3
            || ![
                &inventory.active,
                &inventory.installed_storage,
                &inventory.support.published,
            ]
            .iter()
            .all(|v| sorted(v))
        {
            return Err("incomplete or constrained source".into());
        }
        Ok(inventory)
    }
    fn published(&self, id: &DefinitionId) -> bool {
        self.support.published.binary_search(&pin(id)).is_ok()
    }

    // The complete historical selection is available only where the original
    // source is mounted. Require every binding, not just the number of wires.
    fn check_original(&self, old: &RootSelectionV1, published: &Definitions) -> Result<()> {
        if !old.completion_closures.is_empty()
            || !old.restrictions.is_empty()
            || self.kernel != [pin(&old.kernel)]
            || self.services_profile != [pin(&old.services_profile)]
            || self.commitment_profile != [pin(&old.commitment_profile)]
            || !pins(&old.active).iter().eq(&self.active)
            || !pins(&old.installed_storage)
                .iter()
                .eq(&self.installed_storage)
            || old.bindings.len() != self.interfaces.len()
            || published.len() != self.support.published.len()
        {
            return Err("different original selection".into());
        }
        for (id, d) in published {
            if d.id()? != *id || !self.published(id) {
                return Err("wrong original publication".into());
            }
        }
        old.check_closure(published)?;
        for b in &old.bindings {
            let name = sha(&b.wire_id);
            if self.interfaces.get(&name) != Some(&pin(&b.interface))
                || !self
                    .impact
                    .get(&pin(&b.implementation))
                    .is_some_and(|group| {
                        group.kind == "Implementation" && group.names.binary_search(&name).is_ok()
                    })
            {
                return Err("different original binding".into());
            }
        }
        Ok(())
    }
}

pub(super) struct Draft {
    inventory: Inventory,
    pub(super) selection: RootSelectionV1,
    pub(super) additions: Definitions,
    pub(super) services_changed: bool,
    height: u64,
}

impl Draft {
    pub(super) fn check_inventory(&self, raw: &[u8]) -> Result<()> {
        let signed = Inventory::parse(raw)?;
        if signed.support.selection_sha256 != self.inventory.support.selection_sha256 {
            return Err("different source selection".into());
        }
        Ok(())
    }
    pub(super) fn prepare(raw: &[u8], height: u64) -> Result<Self> {
        let inventory = Inventory::parse(raw)?;
        let (target, selected) = candidate::build()?;
        Self::compare(inventory, target, selected, height)
    }

    fn compare(
        source: Inventory,
        mut target: RootSelectionV1,
        selected: Definitions,
        height: u64,
    ) -> Result<Self> {
        if !(22_437..u64::MAX).contains(&height) {
            return Err("expected a prospective height".into());
        }
        let catalog = release_catalog()?;
        if source.kernel != [pin(&target.kernel)]
            || source.commitment_profile != [pin(&target.commitment_profile)]
            || !target.completion_closures.is_empty()
        {
            return Err("unsupported kernel, commitment or obligations".into());
        }
        let storage = pins(&target.installed_storage);
        let before: BTreeSet<_> = source.installed_storage.iter().cloned().collect();
        let extra: BTreeSet<_> = [
            "world.account_controllers",
            "world.parliament_anonymous_runtime_enactments",
        ]
        .into_iter()
        .map(|name| {
            catalog
                .world_storage
                .get(name)
                .map(pin)
                .ok_or("missing compiled storage")
        })
        .collect::<std::result::Result<_, _>>()?;
        if !before.is_subset(&storage) || !storage.difference(&before).eq(&extra) {
            return Err("unexpected storage installation or removal".into());
        }
        let old: BTreeSet<_> = source.active.iter().cloned().collect();
        let active = pins(&target.active);
        if !old.difference(&active).eq(source.impact.keys()) {
            return Err("unexpected active definition removal".into());
        }
        let mut interface = None;
        let mut wires = BTreeSet::new();
        let mut owners = BTreeMap::new();
        for b in &target.bindings {
            if b.wire_id == candidate::EXTRA_WIRE {
                if interface.replace(b.interface).is_some() {
                    return Err("duplicate new interface".into());
                }
                continue;
            }
            let name = sha(&b.wire_id);
            if source.interfaces.get(&name) != Some(&pin(&b.interface))
                || !wires.insert(name.clone())
            {
                return Err("altered application interface".into());
            }
            let mut groups = source.impact.iter().filter(|(_, g)| {
                g.kind == "Implementation" && g.names.binary_search(&name).is_ok()
            });
            let (origin, _) = groups.next().ok_or("missing original implementation")?;
            if groups.next().is_some()
                || owners
                    .insert(origin, b.implementation)
                    .is_some_and(|prior| prior != b.implementation)
            {
                return Err("split or ambiguous implementation".into());
            }
        }
        let interface = interface.ok_or("missing new Parliament interface")?;
        if owners.len() != 2
            || wires.len() != source.interfaces.len()
            || source
                .impact
                .values()
                .filter(|v| v.kind == "HostProfile" && v.names.is_empty())
                .count()
                != 1
        {
            return Err("incomplete wire replacement".into());
        }
        let replacements: BTreeSet<_> = owners.values().copied().collect();
        // Native instruction implementations need not reference the IVM
        // host. It is an independently selected active definition.
        let hosts = iroha_core::runtime::attestation::active_host_profiles(&target, &selected);
        let [host] = hosts.as_slice() else {
            return Err("unexpected active host set".into());
        };
        if !matches!(selected.get(host), Some(DefinitionDescriptorV1::HostProfile(profile))
            if profile.abi_hash == iroha_adoption_import::TAIRA_DRAFT_HOST_ABI)
        {
            return Err("draft host differs from the manifest verifier".into());
        }
        let mut expected = BTreeSet::from([pin(&interface), pin(host)]);
        for id in &replacements {
            let Some(DefinitionDescriptorV1::Implementation(implementation)) = selected.get(id)
            else {
                return Err("missing implementation".into());
            };
            expected.insert(pin(id));
            if implementation.host_profile.is_some_and(|id| id != *host) {
                return Err("inactive host dependency".into());
            }
        }
        if replacements.len() != 2 || expected.len() != 4 || !active.difference(&old).eq(&expected)
        {
            return Err("unrelated permission or active definition change".into());
        }
        // The modern Parliament module requires a fourth interface. Do not
        // grant that new operation implicitly. Keep the two mandatory OVN
        // closures prospective, never backdate them to the historical plan.
        if target.restrictions.len() != 2 {
            return Err("unexpected admission policy".into());
        }
        for rule in &mut target.restrictions {
            if !matches!(rule.restriction, RestrictionV1::AdmissionClosed(_)) {
                return Err("unexpected restriction kind".into());
            }
            rule.restriction = RestrictionV1::AdmissionClosed(height);
        }
        target.restrictions.push(RestrictionEntryV1 {
            definition: interface,
            restriction: RestrictionV1::Disabled(height),
        });
        target.restrictions.sort_by_key(|entry| entry.definition);
        target.check_closure(&selected)?;
        keyed_state::schema_digest(&target)?;
        if release_support_with_definitions(catalog, &target, &selected)?
            != ReleaseSupport::Supported
        {
            return Err("release cannot execute the proposed selection".into());
        }
        let services_changed = source.services_profile != [pin(&target.services_profile)];
        let additions = selected
            .into_iter()
            .filter(|(id, _)| !source.published(id))
            .collect();
        Ok(Self {
            inventory: source,
            selection: target,
            additions,
            services_changed,
            height,
        })
    }

    fn read_source(selection: &str, definitions: &str) -> Result<(RootSelectionV1, Definitions)> {
        use norito::json::JsonKeyCodec;
        let original: RootSelectionV1 =
            json::from_str(selection).map_err(|_| "invalid source selection")?;
        let rows: BTreeMap<String, DefinitionDescriptorV1> =
            json::from_str(definitions).map_err(|_| "invalid source definitions")?;
        if json::to_json_bounded(&original, 4 << 20)? != selection
            || json::to_json_bounded(&rows, 64 << 20)? != definitions
        {
            return Err("noncanonical donor runtime".into());
        }
        let mut published = Definitions::new();
        for (key, descriptor) in rows {
            let id = DefinitionId::decode_json_key(&key).map_err(|_| "wrong key")?;
            if published.insert(id, descriptor).is_some() {
                return Err("duplicate publication".into());
            }
        }
        Ok((original, published))
    }

    pub(super) fn project(
        selection: &str,
        definitions: &str,
        height: u64,
    ) -> std::result::Result<(Self, Definitions, ChangeSetV1), u32> {
        let (old, mut published) =
            Self::read_source(selection, definitions).map_err(|_| 1251u32)?;
        let raw = Inventory::from_authenticated(&old, &published).map_err(|_| 1252u32)?;
        if sha(&raw) != REVIEW {
            return Err(1253);
        }
        let draft = Self::prepare(&raw, height).map_err(|_| 1254u32)?;
        draft.check_inventory(&raw).map_err(|_| 1255u32)?;
        let change = draft.rehearse(&old, &published).map_err(|_| 1256u32)?;
        for (id, descriptor) in &draft.additions {
            if published.insert(*id, descriptor.clone()).is_some() {
                return Err(1257);
            }
        }
        draft
            .selection
            .check_closure(&published)
            .map_err(|_| 1258u32)?;
        Ok((draft, published, change))
    }
    // Only a real donor can supply the original IDs. Exercise the ordinary
    // ChangeSetV1 rules against the full published map. Zero qualification is
    // intentional: this is a rehearsal and never a governance submission.
    pub(super) fn rehearse(
        &self,
        old: &RootSelectionV1,
        published: &Definitions,
    ) -> Result<ChangeSetV1> {
        self.inventory.check_original(old, published)?;
        if hex::encode(old.id()?.0)
            != "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b"
        {
            return Err("original does not match the activated Parliament successor".into());
        }
        let t = &self.selection;
        let mut transitions = Vec::new();
        for id in &t.installed_storage {
            if old.installed_storage.binary_search(id).is_err() {
                transitions.push(Step::InstallStorage(*id));
            }
        }
        for id in &t.active {
            if old.active.binary_search(id).is_err() {
                transitions.push(Step::Activate(*id));
            }
        }
        if self.services_changed {
            transitions.push(Step::SetServicesProfile(t.services_profile));
        }
        for binding in &t.bindings {
            transitions.push(Step::Bind(binding.clone()));
        }
        for r in &t.restrictions {
            let restriction = match r.restriction {
                RestrictionV1::AdmissionClosed(_) => RestrictionKindV1::AdmissionClosed,
                RestrictionV1::Disabled(_) => RestrictionKindV1::Disabled,
                _ => return Err("unknown transition".into()),
            };
            transitions.push(Step::Restrict {
                definition: r.definition,
                restriction,
            });
        }
        for id in &old.active {
            if t.active.binary_search(id).is_err() {
                transitions.push(Step::Restrict {
                    definition: *id,
                    restriction: RestrictionKindV1::Disabled,
                });
                transitions.push(Step::Deactivate(*id));
            }
        }
        let change = ChangeSetV1 {
            network: candidate::network()?,
            root: RootScopeV1::Universal,
            predecessor: old.id()?,
            successor: t.id()?,
            effective_height: self.height,
            publish: self.additions.values().cloned().collect(),
            transitions,
            qualification: [0; 32],
        };
        let applied = change.apply(old, published)?;
        if applied.selection != *t || applied.published != self.additions {
            return Err("runtime transition did not reproduce the reviewed draft".into());
        }
        Ok(change)
    }
}
