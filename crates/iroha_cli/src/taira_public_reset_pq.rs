//! Public-only commitments to four already-enrolled PQ seats. Private custody
//! stays in its original directory for the entire handoff and is never serialized.

use super::*;
use iroha_data_model::{NetworkId, sumeragi::epoch::BeaconEpochBindingV1};

const ROOT: &str = "/data/taira-kusd/private/runtime/taira-public-reset";
const SCHEMA: &str = "iroha.taira.public-reset.pq-bootstrap.v1";
const MAX_WIRE: u64 = iroha_data_model::sumeragi_finality::MAX_FINALITY_BLOCK_BYTES as u64;
const MAX_PINS: u64 = MAX_WIRE + 1024 * 1024;
type Pins = (Vec<u8>, NetworkId, String, Vec<PublicKey>);

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct Plan {
    pub(super) schema: String,
    pub(super) genesis_manifest: Vec<u8>,
    pub(super) genesis_public_key: PublicKey,
    pub(super) seats: Vec<Seat>,
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct Seat {
    pub(super) validator: String,
    pub(super) source_path: String,
    pub(super) pins_sha256: String,
    pub(super) enrollment_sha256: String,
}

/// A single commissioning workspace must own all seats and the original manifest.
fn attempt_for(path: &Path, validator: &str) -> Result<PathBuf> {
    validate_absolute_normal_path(path, "PQ seat")?;
    let attempt = path
        .ancestors()
        .nth(3)
        .ok_or_else(|| eyre!("missing PQ attempt"))?;
    let suffix = attempt
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.strip_prefix("cutover-"))
        .ok_or_else(|| eyre!("invalid PQ attempt name"))?;
    validate_lower_hex("PQ attempt", suffix, 32)?;
    if attempt.parent() != Some(Path::new(ROOT))
        || !VALIDATOR_SLUGS.contains(&validator)
        || path.as_os_str()
            != attempt
                .join("pq")
                .join(validator)
                .join("pq-finality")
                .as_os_str()
    {
        return Err(eyre!("PQ seat is outside its exact deployment workspace"));
    }
    Ok(attempt.to_owned())
}

fn private_publication(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let label = "PQ public enrollment or pins";
    validate_no_symlink_ancestors(path, label)?;
    let pinned = pin_owner_private_file(path, label)?;
    #[cfg(unix)]
    if pinned.snapshot.mode & 0o7777 != 0o600 {
        return Err(eyre!("PQ public inputs must have mode 0600"));
    }
    read_pinned_bytes(path, label, pinned.file, &pinned.snapshot, limit)
}

fn publications(directory: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
    validate_owner_private_dir(directory, "PQ seat")?;
    validate_owner_private_dir(&directory.join("export"), "PQ seat export")?;
    let pins = private_publication(&directory.join("pins.norito"), MAX_PINS)?;
    let enrollment = private_publication(&directory.join("export/enrollment.norito"), 8192)?;
    Ok((pins, enrollment))
}

pub(super) fn verify_seat(seat: &Seat, directory: &Path) -> Result<()> {
    let (pins, enrollment) = publications(directory)?;
    if sha256_hex(&pins) != seat.pins_sha256 || sha256_hex(&enrollment) != seat.enrollment_sha256 {
        return Err(eyre!(
            "PQ publication differs from the signed seat inventory"
        ));
    }
    Ok(())
}

impl Plan {
    pub(super) fn load(
        public_inputs: &Path,
        authority: &PublicKey,
        paths: &[PathBuf],
    ) -> Result<Self> {
        if paths.len() != VALIDATOR_SLUGS.len() {
            return Err(eyre!("expected four ordered PQ seat directories"));
        }
        let mut seats = Vec::with_capacity(paths.len());
        for (path, validator) in paths.iter().zip(VALIDATOR_SLUGS) {
            if attempt_for(path, validator)?.join("public-inputs") != public_inputs {
                return Err(eyre!(
                    "seat and signed genesis belong to different attempts"
                ));
            }
            let (pins, enrollment) = publications(path)?;
            seats.push(Seat {
                validator: validator.to_owned(),
                source_path: path
                    .to_str()
                    .ok_or_else(|| eyre!("non-UTF8 PQ path"))?
                    .to_owned(),
                pins_sha256: sha256_hex(&pins),
                enrollment_sha256: sha256_hex(&enrollment),
            });
        }
        let (_, genesis_manifest) = read_json::<iroha_genesis::RawGenesisTransaction>(
            &public_inputs.join("genesis.json"),
            "PQ genesis manifest",
        )?;
        Ok(Self {
            schema: SCHEMA.into(),
            genesis_manifest,
            genesis_public_key: authority.clone(),
            seats,
        })
    }

    pub(super) fn validate(&self, inventory: &InventoryV1) -> Result<()> {
        if inventory.beacon_bootstrap.is_some()
            || self.schema != SCHEMA
            || self.seats.len() != VALIDATOR_SLUGS.len()
            || self.genesis_public_key.try_algorithm()? != Algorithm::MlDsa
            || self.genesis_manifest.is_empty()
        {
            return Err(eyre!("invalid PQ bootstrap inventory"));
        }
        let mut seen = BTreeSet::new();
        let mut attempts = BTreeSet::new();
        for (seat, slug) in self.seats.iter().zip(VALIDATOR_SLUGS) {
            validate_lower_hex("pins SHA-256", &seat.pins_sha256, 64)?;
            validate_lower_hex("enrollment SHA-256", &seat.enrollment_sha256, 64)?;
            attempts.insert(attempt_for(Path::new(&seat.source_path), slug)?);
            if seat.validator != slug
                || !seen.insert(&seat.enrollment_sha256)
                || seat.pins_sha256 != self.seats[0].pins_sha256
            {
                return Err(eyre!(
                    "PQ seats must have unique ordered enrollments and identical pins"
                ));
            }
        }
        if attempts.len() != 1 {
            return Err(eyre!("PQ inventory mixes commissioning attempts"));
        }
        Ok(())
    }

    pub(super) fn genesis(
        &self,
        inventory: &InventoryV1,
        wire: &[u8],
    ) -> Result<iroha_genesis::ValidatedGenesisBundle> {
        self.validate(inventory)?;
        let manifest = json::from_slice(&self.genesis_manifest)?;
        let validated = iroha_genesis::validate_prepared_genesis_bundle(
            wire,
            &manifest,
            &self.genesis_public_key,
            inventory.next_genesis_hash.parse()?,
        )?;
        let epoch = iroha_data_model::sumeragi_finality::authenticated_genesis(validated.block())
            .map_err(|error| eyre!(error.to_string()))?
            .into_parts()
            .0;
        let mut expected = inventory
            .validator_clients
            .iter()
            .map(|client| client.peer_id.parse::<PeerId>())
            .collect::<Result<Vec<_>, _>>()?;
        expected.sort();
        if epoch.authorization.beacon != BeaconEpochBindingV1::PqV1
            || epoch.mode != iroha_data_model::parameter::system::ConsensusMode::Npos
            || expected.len() != VALIDATOR_SLUGS.len()
            || epoch
                .committee
                .iter()
                .map(|seat| &seat.validator)
                .ne(expected.iter())
            || expected.iter().any(|peer| {
                peer.public_key() == &self.genesis_public_key
                    || peer.public_key().try_algorithm().ok() != Some(Algorithm::MlDsa)
            })
        {
            return Err(eyre!(
                "PQ inventory does not match the authenticated NPoS genesis seats"
            ));
        }
        Ok(validated)
    }
}

/// Re-derive enrollment assignments before both assembly and authorization.
/// A signed digest is meaningful only after checking which network and seat it names.
pub(super) fn validate_sources(inventory: &InventoryV1, public_inputs: &Path) -> Result<()> {
    let plan = inventory
        .pq_bootstrap
        .as_ref()
        .ok_or_else(|| eyre!("missing PQ plan"))?;
    let path = public_inputs.join("genesis.signed.nrt");
    let (file, snapshot) = open_pinned_regular(&path, "PQ signed genesis")?;
    let wire = read_pinned_bytes(&path, "PQ signed genesis", file, &snapshot, MAX_WIRE)?;
    let genesis = plan.genesis(inventory, &wire)?;
    let network = NetworkId::from_genesis_hash(genesis.block().hash());
    let digest = sha256_hex(&wire);
    let mut assignments = BTreeMap::new();
    let mut keys = BTreeSet::new();
    let mut pinned_execution = None;
    for ((validator, client), seat) in inventory
        .validators
        .iter()
        .zip(&inventory.validator_clients)
        .zip(&plan.seats)
    {
        let path = Path::new(&seat.source_path);
        if validator.slug != seat.validator
            || client.slug != seat.validator
            || digest != artifact(&validator.artifacts, "genesis")?.sha256
        {
            return Err(eyre!("PQ seat or genesis artifact substitution"));
        }
        let (pins, enrollment) = publications(path)?;
        if sha256_hex(&pins) != seat.pins_sha256
            || sha256_hex(&enrollment) != seat.enrollment_sha256
        {
            return Err(eyre!("PQ enrollment changed during assembly"));
        }
        let (identity, execution): (PublicKey, PublicKey) = norito::decode_canonical_with_limits(
            &enrollment,
            norito::canonical_decode_limits(enrollment.len()),
        )?;
        let validator_id = client.peer_id.parse::<PeerId>()?;
        if validator_id.public_key() != &identity
            || execution == plan.genesis_public_key
            || execution.try_algorithm()? != Algorithm::MlDsa
            || !keys.insert(execution.clone())
            || assignments.insert(validator_id, execution).is_some()
        {
            return Err(eyre!("invalid or repeated PQ seat or execution key"));
        }
        if pinned_execution.is_none() {
            let (genesis_wire, id, chain, roster): Pins = norito::decode_canonical_with_limits(
                &pins,
                norito::canonical_decode_limits(pins.len()),
            )?;
            if id != network || genesis_wire != wire || chain != inventory.chain_id {
                return Err(eyre!(
                    "PQ execution pins belong to another network or genesis"
                ));
            }
            pinned_execution = Some(roster);
        }
    }
    if assignments.len() != VALIDATOR_SLUGS.len()
        || assignments
            .keys()
            .any(|validator| keys.contains(validator.public_key()))
        || pinned_execution
            .as_ref()
            .is_none_or(|roster| roster.iter().ne(assignments.values()))
    {
        return Err(eyre!(
            "execution pins must follow the signed roster with independent keys"
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn sample_plan(inventory: &InventoryV1) -> Plan {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x32; 32], Algorithm::MlDsa);
    Plan {
        schema: SCHEMA.into(),
        genesis_manifest: inventory.threshold_plan().unwrap().genesis_manifest.clone(),
        genesis_public_key: key.public_key().clone(),
        seats: VALIDATOR_SLUGS
            .into_iter()
            .map(|slug| Seat {
                validator: slug.to_owned(),
                source_path: format!("{ROOT}/cutover-{}/pq/{slug}/pq-finality", "a".repeat(32)),
                pins_sha256: sha256_hex(b"test pins"),
                enrollment_sha256: sha256_hex(slug.as_bytes()),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seats_require_exactly_one_ceremony_and_a_single_attempt() {
        let _guard = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
        let mut inventory = sample_inventory_fixture();
        assert_eq!(inventory.canary_kinds().len(), 8);
        let plan = sample_plan(&inventory);
        inventory.pq_bootstrap = Some(plan.clone());
        assert!(plan.validate(&inventory).is_err());
        assert!(inventory.threshold_plan().is_err());
        inventory.beacon_bootstrap = None;
        plan.validate(&inventory).unwrap();
        assert!(inventory.threshold_plan().is_err());
        assert_eq!(
            inventory.canary_kinds(),
            &["onboarding", "faucet", "write_canary"]
        );
        let json = json::to_vec(&inventory).unwrap();
        let back: InventoryV1 = json::from_slice(&json).unwrap();
        back.pq_bootstrap.as_ref().unwrap().validate(&back).unwrap();
        assert!(back.threshold_plan().is_err());
        for case in 0..7 {
            let mut invalid = plan.clone();
            match case {
                0 => {
                    invalid.seats.pop();
                }
                1 => invalid.seats.swap(0, 1),
                2 => invalid.seats[0].pins_sha256 = sha256_hex(b"different"),
                3 => invalid.seats[0].enrollment_sha256 = plan.seats[1].enrollment_sha256.clone(),
                4 => invalid.seats[0].source_path.push_str("/../pq-finality"),
                5 => {
                    invalid.seats[0].source_path = plan.seats[0]
                        .source_path
                        .replace(&"a".repeat(32), &"b".repeat(32))
                }
                _ => invalid.seats[0].source_path = plan.seats[1].source_path.clone(),
            }
            assert!(invalid.validate(&inventory).is_err(), "case {case}");
        }
    }
}
