//! Reproduce an unsigned release descriptor from independently reviewed local inputs.
//! No executable is started. Matching local bytes cannot establish provenance, governance
//! approval, attestation, runtime activation or successful execution of the two successors.
//!
//! The private directory contains an iroha3d_pq image, its canonical BuildStatus in
//! source.manifest, the selected RootSelectionV1 and the target's published definition map
//! in runtime-selection.norito and runtime-definitions.norito. release-review.sha256
//! lists those four inputs in that order, lowercase SHA256SUMS, two spaces and LF.
//! Each seat authenticates the review independently. The review is never a trust root.
use iroha_core::{
    release_identity::wire_schema_hash,
    runtime::{
        ReleaseCatalog,
        attestation::{ReleaseSupport, release_digest, release_support_with_definitions},
        keyed_state, release_catalog, stock_replay,
    },
};
use iroha_data_model::{
    runtime::definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1, SelectionId},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Write as _, io::Read};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Definitions = BTreeMap<DefinitionId, DefinitionDescriptorV1>;
const IMAGE: &str = "iroha3d_pq";
const BUILD: &str = "source.manifest";
const SELECTION: &str = "runtime-selection.norito";
const DEFINITIONS: &str = "runtime-definitions.norito";
const REVIEW: &str = "release-review.sha256";
const MAX_IMAGE: u64 = 2 << 30;
const CONTROLLERS: &str = "world.account_controllers";

#[derive(Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaValidatorReleaseV1")]
struct Release {
    network: [u8; 32],
    validator: String,
    image_size: u64,
    image_sha256: [u8; 32],
    build_sha256: [u8; 32],
    review_sha256: [u8; 32],
    runtime_release: [u8; 32],
    selection: SelectionId,
    selection_sha256: [u8; 32],
    published_sha256: [u8; 32],
    controllers: DefinitionId,
    keyed_schema: [u8; 32],
    stock_selected: bool,
}

fn decode<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
    bytes: &[u8],
) -> Result<T> {
    let value: T =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    if norito::encode_canonical(&value)? != bytes {
        return Err("noncanonical release input".into());
    }
    Ok(value)
}

fn check_runtime(
    catalog: &ReleaseCatalog,
    selection: &RootSelectionV1,
    published: &Definitions,
) -> Result<(DefinitionId, [u8; 32])> {
    let controllers = *catalog
        .world_storage
        .get(CONTROLLERS)
        .ok_or("missing controller descriptor")?;
    if selection
        .installed_storage
        .binary_search(&controllers)
        .is_err()
        || published.get(&controllers) != catalog.definitions.get(&controllers)
        || !published.contains_key(&controllers)
    {
        return Err("target does not install the reviewed controller storage".into());
    }
    // Recompute IDs even for inactive published rows. Older definitions can remain
    // published, but the release must actually implement the selected closure.
    for (id, descriptor) in published {
        if descriptor.id()? != *id {
            return Err("published runtime definition identity differs".into());
        }
    }
    selection.check_closure(published)?;
    if release_support_with_definitions(catalog, selection, published)? != ReleaseSupport::Supported
    {
        return Err("unsupported executable selection".into());
    }
    // Taira already uses keyed State. Admission must retain its State-level owners.
    Ok((controllers, keyed_state::schema_digest(selection)?))
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn check_review(review: &[u8], digests: [[u8; 32]; 4]) -> Result<()> {
    let mut expected = String::new();
    for (name, digest) in [IMAGE, BUILD, SELECTION, DEFINITIONS]
        .into_iter()
        .zip(digests)
    {
        writeln!(expected, "{}  {name}", hex::encode(digest))?;
    }
    if expected.as_bytes() != review {
        return Err("release inputs differ from their independent review".into());
    }
    Ok(())
}

// These launcher diagnostics reject ordinary mixups, including a renamed copy
// of this verifier. Only the independently reviewed whole-image digest binds
// the actual binary. Never grant approval based on executable strings.
const LAUNCHER: &[u8] = b"Created Taira pq-finality/export/enrollment.norito";
const IMPORTER: &[u8] = b"usage: taira-verify-history DIRECTORY";
const CHUNK: usize = 1 << 20;

// Admit native release images independently of the review host's architecture.
// Reject scripts, object files and text inventories renamed to the daemon.
fn native_image(header: &[u8]) -> bool {
    match header {
        [0x7f, b'E', b'L', b'F', 1 | 2, order, 1, ..] if header.len() >= 64 => {
            let kind = [header[16], header[17]];
            match order {
                1 => matches!(u16::from_le_bytes(kind), 2 | 3),
                2 => matches!(u16::from_be_bytes(kind), 2 | 3),
                _ => false,
            }
        }
        [0xcf | 0xce, 0xfa, 0xed, 0xfe, ..] => header.get(12..16) == Some(&[2, 0, 0, 0]),
        [0xfe, 0xed, 0xfa, 0xcf | 0xce, ..] => header.get(12..16) == Some(&[0, 0, 0, 2]),
        [0xca, 0xfe, 0xba, 0xbe | 0xbf, 0, 0, 0, 1..=255, ..] => true,
        [b'M', b'Z', ..] if header.len() >= 64 => {
            let start = u32::from_le_bytes([header[60], header[61], header[62], header[63]]);
            usize::try_from(start)
                .ok()
                .and_then(|s| header.get(s..))
                .is_some_and(|data| data.starts_with(b"PE\0\0"))
        }
        _ => false,
    }
}

fn hash_image(input: impl Read, length: u64, commit: &str) -> Result<[u8; 32]> {
    if !(1..=MAX_IMAGE).contains(&length)
        || commit.len() != 40
        || !commit
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        || commit.bytes().all(|c| c == b'0')
    {
        return Err("invalid validator extent or release commit".into());
    }
    let mut reader = input.take(length + 1);
    let mut hash = Sha256::new();
    let mut launcher = false;
    let mut source = false;
    let mut seen = 0u64;
    let mut carry = 0;
    let overlap = LAUNCHER.len().max(IMPORTER.len()).max(commit.len()) - 1;
    let mut buffer = vec![0; CHUNK + overlap];
    loop {
        let n = usize::try_from((length - seen).min(CHUNK as u64))?;
        if n == 0 {
            break;
        }
        reader.read_exact(&mut buffer[carry..carry + n])?;
        if seen == 0 && !native_image(&buffer[..n]) {
            return Err("expected a native validator image".into());
        }
        seen += u64::try_from(n)?;
        let bytes = &buffer[..carry + n];
        hash.update(&bytes[carry..]);
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|s| s == needle);
        if contains(IMPORTER) {
            return Err("offline verifier cannot serve as a Taira validator".into());
        }
        launcher = launcher || contains(LAUNCHER);
        source = source || contains(commit.as_bytes());
        let end = bytes.len();
        carry = end.min(overlap);
        buffer.copy_within(end - carry..end, 0);
    }
    if reader.read(&mut [0])? != 0 || !launcher || !source {
        return Err("validator contents do not match the reviewed PQ launcher build".into());
    }
    Ok(hash.finalize().into())
}

pub(super) fn prepare(directory: &PrivateDirectory) -> Result<Vec<u8>> {
    directory.revalidate()?;
    let review = directory.read(REVIEW, 1024)?;
    let source = directory.read(BUILD, 64 << 10)?;
    let selection_bytes = directory.read(SELECTION, 8 << 20)?;
    let definitions = directory.read(DEFINITIONS, 64 << 20)?;
    let catalog = release_catalog()?;
    // Infer the exact BuildStatus from Core's typed release owner.
    let build = decode(&source)?;
    let runtime_release = release_digest(&build, catalog)?;
    if build.version.is_empty()
        || build.wire_schema_hash != hex::encode(wire_schema_hash())
        || [&build.cargo_features, &build.target_triple]
            .iter()
            .any(|s| s.is_empty() || s.as_str() == "unknown")
    {
        return Err("missing validator profile or mismatched wire identity".into());
    }
    let image = directory.open_retained_regular(IMAGE)?;
    let image_size = image.file().metadata()?.len();
    let image_sha256 = hash_image(image.file(), image_size, &build.git_commit_sha)?;
    let build_sha256 = sha(&source);
    let selection_sha256 = sha(&selection_bytes);
    let published_sha256 = sha(&definitions);
    check_review(
        &review,
        [
            image_sha256,
            build_sha256,
            selection_sha256,
            published_sha256,
        ],
    )?;
    let selection: RootSelectionV1 = decode(&selection_bytes)?;
    let (controllers, keyed_schema) = check_runtime(catalog, &selection, &decode(&definitions)?)?;
    let descriptor = Release {
        network: TAIRA_NETWORK_ID_V1,
        validator: IMAGE.into(),
        image_size,
        image_sha256,
        build_sha256,
        review_sha256: sha(&review),
        runtime_release,
        selection: selection.id()?,
        selection_sha256,
        published_sha256,
        controllers,
        keyed_schema,
        stock_selected: stock_replay::selected(&selection),
    };
    let bytes = norito::encode_canonical(&descriptor)?;
    if decode::<Release>(&bytes)? != descriptor {
        return Err("release descriptor readback differs".into());
    }
    image.revalidate()?;
    directory.revalidate()?;
    Ok(bytes)
}

/// Compare independently authorized bytes to the actual files on this seat.
pub(super) fn recheck(directory: &PrivateDirectory, approved: &[u8]) -> Result<()> {
    if prepare(directory)? != approved {
        return Err("reviewed release is not the local validator release".into());
    }
    Ok(())
}

/// Compare support with the exact runtime profile of the reviewed validator.
pub(super) fn runtime_digest(approved: &[u8]) -> Result<[u8; 32]> {
    Ok(decode::<Release>(approved)?.runtime_release)
}

/// Bind the published selection and definitions to the actual candidate.
/// Execute this after the native cold decoder has verified canonical storage.
pub(super) fn check_target(approved: &[u8], selection: &str, definitions: &str) -> Result<()> {
    let release: Release = decode(approved)?;
    let selected: RootSelectionV1 = norito::json::from_str(selection)?;
    use norito::json::JsonKeyCodec;
    let mut published = Definitions::new();
    let raw: BTreeMap<String, DefinitionDescriptorV1> = norito::json::from_str(definitions)?;
    for (key, descriptor) in raw {
        let id = DefinitionId::decode_json_key(&key)?;
        if descriptor.id()? != id || published.insert(id, descriptor).is_some() {
            return Err("incorrect or duplicate published definition".into());
        }
    }
    if sha(&norito::encode_canonical(&selected)?) != release.selection_sha256
        || sha(&norito::encode_canonical(&published)?) != release.published_sha256
    {
        return Err("target runtime does not match reviewed release".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_importer_development_or_truncated_validator() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let mut header = [0; 64];
        header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        header[16] = 3;
        let bytes = [&header[..], LAUNCHER, commit.as_bytes(), IMPORTER].concat();
        assert!(hash_image(&bytes[..], bytes.len() as u64, commit).is_err());
        assert!(hash_image(&bytes[..], bytes.len() as u64, "local-fast-build").is_err());
        assert!(hash_image(&bytes[..], MAX_IMAGE + 1, commit).is_err());
        let text = [LAUNCHER, commit.as_bytes()].concat();
        assert!(hash_image(&text[..], text.len() as u64, commit).is_err());
        let data = [&header[..], LAUNCHER, commit.as_bytes()].concat();
        assert!(hash_image(&data[..], data.len() as u64 + 1, commit).is_err());
        assert!(hash_image(&data[..], data.len() as u64 - 1, commit).is_err());
        assert!(hash_image(&data[..], data.len() as u64, &"b".repeat(40)).is_err());
    }

    #[test]
    fn review_binds_each_exact_file_and_order() {
        let hashes = [[1; 32], [2; 32], [3; 32], [4; 32]];
        let rows = format!(
            "{}  iroha3d_pq\n{}  source.manifest\n{}  runtime-selection.norito\n{}  runtime-definitions.norito\n",
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "04".repeat(32)
        );
        check_review(rows.as_bytes(), hashes).unwrap();
        for i in 0..4 {
            let mut other = hashes;
            other[i][0] ^= 1;
            assert!(check_review(rows.as_bytes(), other).is_err());
        }
        assert!(check_review(rows.trim_end().as_bytes(), hashes).is_err());
    }

    #[test]
    fn a_closed_keyed_candidate_is_reviewable_and_target_must_match() {
        use iroha_core::runtime::ironwood;
        use iroha_crypto::{Hash, HashOf};
        use iroha_data_model::NetworkId;
        use norito::json::{self, JsonKeyCodec};
        // An isolated test network. These changes only construct a fixture.
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::prehashed([0x25; 32]),
        ));
        let (repaired, mut published) = ironwood::taira_repaired_chain(network).unwrap();
        let applied = ironwood::taira_time_ironwood_change_set(
            network, 100, [0x27; 32], &repaired, &published,
        )
        .unwrap()
        .apply(&repaired, &published)
        .unwrap();
        published.extend(applied.published);
        let mut selection = applied.selection;
        for height in [200, 300] {
            let (_, step) = keyed_state::taira_next_change_set(
                network, &selection, &published, height, [9; 32],
            )
            .unwrap();
            let next = step.apply(&selection, &published).unwrap();
            published.extend(next.published);
            selection = next.selection;
        }
        let (controllers, keyed_schema) =
            check_runtime(release_catalog().unwrap(), &selection, &published).unwrap();
        let descriptor = Release {
            network: TAIRA_NETWORK_ID_V1,
            validator: IMAGE.into(),
            image_size: 1,
            image_sha256: [1; 32],
            build_sha256: [2; 32],
            review_sha256: [3; 32],
            runtime_release: [4; 32],
            selection: selection.id().unwrap(),
            selection_sha256: sha(&norito::encode_canonical(&selection).unwrap()),
            published_sha256: sha(&norito::encode_canonical(&published).unwrap()),
            controllers,
            keyed_schema,
            stock_selected: stock_replay::selected(&selection),
        };
        let release = norito::encode_canonical(&descriptor).unwrap();
        let mut rows = BTreeMap::new();
        for (id, definition) in published {
            let mut key = String::new();
            id.encode_json_key(&mut key);
            let field: String = json::from_str(&key).unwrap();
            rows.insert(field, definition);
        }
        let active = json::to_json(&selection).unwrap();
        let definitions = json::to_json_bounded(&rows, 64 << 20).unwrap();
        check_target(&release, &active, &definitions).unwrap();
        assert!(check_target(&release, &active, "{}").is_err());
        let old = json::to_json(&repaired).unwrap();
        assert!(check_target(&release, &old, &definitions).is_err());
    }

    #[test]
    fn controller_omission_substitution_and_keyed_downgrade_fail() {
        let catalog = release_catalog().unwrap();
        let mut selection = catalog.baseline.clone();
        let mut definitions = catalog.definitions.clone();
        let id = catalog.world_storage[CONTROLLERS];
        assert!(check_runtime(catalog, &selection, &definitions).is_err());
        selection.installed_storage.retain(|s| *s != id);
        assert!(check_runtime(catalog, &selection, &definitions).is_err());
        let replacement = definitions[&catalog.world_storage["world.accounts"]].clone();
        definitions.insert(id, replacement);
        assert!(check_runtime(catalog, &catalog.baseline, &definitions).is_err());
        let mut raw = norito::encode_canonical(&selection).unwrap();
        raw.push(0);
        assert!(decode::<RootSelectionV1>(&raw).is_err());
    }
}
