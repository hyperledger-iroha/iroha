//! Reproduce an unsigned release descriptor from independently reviewed local inputs.
//! No executable is started. Matching local bytes cannot establish provenance, governance
//! approval, attestation, runtime activation or successful execution of the two successors.
//!
//! The private directory contains six reviewed files: an iroha3d_taira image, the
//! canonical BuildStatus that this image writes with `build-manifest` as source.manifest,
//! the selected RootSelectionV1 and the target's published definition map in
//! runtime-selection.norito and runtime-definitions.norito, the unchanged result.json that
//! `taira_release.py prepare` wrote for this image, and the features with which Cargo built
//! every package of it in resolved-features.txt. The build record must also name the seat
//! signer, `taira-cut-run`, `taira-cut-transactions` and this program. release-review.sha256
//! lists them in that order, lowercase SHA256SUMS, two spaces and LF.
//! Each seat authenticates the review independently. The review is never a trust root.
//!
//! Whoever signs or assembles a request uses the State converter of the release itself:
//! [`check_program`] refuses every other build of this program. Commands that only show or
//! compute something stay open, see [`check_action`].
use iroha_adoption_import::taira_cut::release::{Release, SourceRecord, fingerprint, object_id};
use iroha_core::{
    release_identity::wire_schema_hash,
    runtime::{
        ReleaseCatalog,
        attestation::{ReleaseSupport, release_digest, release_support_with_definitions},
        keyed_state, release_catalog, stock_replay,
    },
};
use iroha_data_model::{
    runtime::definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Write as _, io::Read};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Definitions = BTreeMap<DefinitionId, DefinitionDescriptorV1>;
const IMAGE: &str = "iroha3d_taira";
const BUILD: &str = "source.manifest";
const SELECTION: &str = "runtime-selection.norito";
const DEFINITIONS: &str = "runtime-definitions.norito";
const RECORD: &str = "result.json";
const FEATURES: &str = "resolved-features.txt";
const SEAT_SIGNER: &str = "taira-seat-sign";
/// The program that makes the first two new blocks. It is not the node.
const CUT_RUN: &str = "taira-cut-run";
/// This program. It computes values that the validators sign, so the build record names it too.
/// The Cargo run that builds it is the one of `taira-cut-run`. A record with only one of the
/// two is refused.
const HISTORY: &str = "taira-verify-history";
/// The program that makes the two transactions of A+1 and A+2. It tells the owner of the account
/// what the 32 bytes to sign stand for. The same Cargo run builds it.
const TRANSACTIONS: &str = "taira-cut-transactions";
const REVIEW: &str = "release-review.sha256";
/// Features that the node must not have, and what each of them would add. Test fixtures bring,
/// for example, a test committee for an adopted store. The program that makes A+1 and A+2 opens
/// the State at A and executes blocks outside the consensus, which no node may do.
/// source.manifest names only the features of the launcher package and cannot show them.
const FORBIDDEN: [(&str, &str, &str); 3] = [
    ("iroha_core", "iroha-core-tests", "test fixtures"),
    ("iroha_core", "taira-cut", "the part of taira-cut-run"),
    ("iroha_data_model", "test-fixtures", "test fixtures"),
];
/// The public package `blstrs` asks for this feature of the public package `group` in every
/// ordinary build. It only adds the module `group::tests`, which nothing in this tree uses.
const ORDINARY: (&str, &str) = ("group", "tests");
const MAX_IMAGE: u64 = 2 << 30;
const CONTROLLERS: &str = "world.account_controllers";

/// Whether a feature is named after tests, simulators or injected faults: `test-utils`,
/// `zk-tests`, `kagemusha-simulator`, `sim`, `fault_injection`. `latest` and `simd` are not.
fn only_for_tests(feature: &str) -> bool {
    let words = format!("-{}-", feature.replace('_', "-"));
    [
        "-test-",
        "-tests-",
        "-sim-",
        "-simulator-",
        "-fault-injection-",
    ]
    .iter()
    .any(|word| words.contains(word))
}

/// Require a complete feature list of exactly this node without any forbidden feature.
///
/// The first three lines are `commit ID`, `target TRIPLE` and `executable SHA256`. One line
/// `PACKAGE VERSION FEATURES` follows for each package that Cargo compiled. FEATURES are
/// sorted and joined by commas, or `-` for none. The package lines ascend without repeats.
/// A package that Cargo compiled twice with other features has two lines.
fn check_features(list: &[u8], commit: &str, target: &str, image: [u8; 32]) -> Result<()> {
    let list = std::str::from_utf8(list)?;
    let head = format!(
        "commit {commit}\ntarget {target}\nexecutable {}\n",
        hex::encode(image)
    );
    let rows = list
        .strip_prefix(&head)
        .and_then(|rows| rows.strip_suffix('\n'))
        .ok_or("the feature list describes another build")?;
    let mut previous = "";
    let mut seen = [false; FORBIDDEN.len()];
    for row in rows.split('\n') {
        let mut parts = row.split(' ');
        let (Some(package), Some(version), Some(features), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err("invalid row in the feature list".into());
        };
        let names: Vec<_> = features.split(',').collect();
        if row <= previous
            || package.is_empty()
            || version.is_empty()
            || names.iter().any(|name| name.is_empty())
            || !names.is_sorted_by(|a, b| a < b)
        {
            return Err("invalid row in the feature list".into());
        }
        previous = row;
        for ((owner, feature, part), seen) in FORBIDDEN.iter().zip(&mut seen) {
            if package == *owner {
                *seen = true;
                if names.contains(feature) {
                    return Err(format!("the release contains {part}: {row}").into());
                }
            }
        }
        // No package may have such a feature, also none that is not named above.
        if let Some(name) = names
            .iter()
            .find(|name| only_for_tests(name) && (package, **name) != ORDINARY)
        {
            return Err(format!("the release contains {package}/{name}, only for tests").into());
        }
    }
    // A list that omits these packages proves nothing about them.
    if seen.contains(&false) {
        return Err("the feature list is incomplete".into());
    }
    Ok(())
}

/// Bind the build record to the source manifest and to the exact image. The caller has
/// already found `commit` inside the image.
fn source_record(
    record: &[u8],
    features: &[u8],
    commit: &str,
    target: &str,
    image: [u8; 32],
    size: u64,
) -> Result<SourceRecord> {
    use norito::json::Value;
    check_features(features, commit, target, image)?;
    let value = norito::json::parse_value(std::str::from_utf8(record)?)?;
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("the build record has no {name}"))
    };
    for (name, wanted) in [
        ("commit", commit),
        ("target", target),
        ("profile", "release"),
    ] {
        if text(name)? != wanted {
            return Err(
                format!("the build record names another {name} than the executable").into(),
            );
        }
    }
    let (tree, signer) = (text("tree")?, text("signer_fingerprint")?);
    let flag = |name: &str| value.get(name).and_then(Value::as_bool) == Some(true);
    if !object_id(commit)
        || !object_id(tree)
        || !fingerprint(signer)
        || !flag("source_unchanged")
        || !flag("toolchain_unchanged")
    {
        return Err("the build record does not describe an authenticated source".into());
    }
    // The record also holds the digests of two more lists, each from its own Cargo run: the one
    // of the signer, and the one of the run that builds `taira-cut-run`, `taira-cut-transactions`
    // and this program.
    // Only that second run may contain `iroha_core/taira-cut`, and the node's list above never
    // does. The build refuses test-only features in all of them.
    if text("resolved_features_sha256")? != hex::encode(sha(features))
        || super::digest(text("seat_signer_features_sha256")?)? == [0; 32]
        || super::digest(text("cut_run_features_sha256")?)? == [0; 32]
    {
        return Err("the build record describes other feature lists".into());
    }
    let rows = value
        .get("artifacts")
        .and_then(Value::as_array)
        .ok_or("the build record lists no executable")?;
    let artifact = |name: &str| {
        let named = |row: &&Value| row.get("name").and_then(Value::as_str) == Some(name);
        let mut own = rows.iter().filter(named);
        match (own.next(), own.next()) {
            (Some(row), None) => Ok(row),
            _ => Err(format!("the build record must list {name} exactly once")),
        }
    };
    let row = artifact(IMAGE)?;
    if row.get("sha256").and_then(Value::as_str) != Some(hex::encode(image).as_str())
        || row.get("size").and_then(Value::as_u64) != Some(size)
    {
        return Err("the build record describes another executable".into());
    }
    let program = |name: &str| -> Result<[u8; 32]> {
        let row = artifact(name)?;
        if !matches!(row.get("size").and_then(Value::as_u64), Some(1..)) {
            return Err(format!("the build record has no size of {name}").into());
        }
        let digest = row.get("sha256").and_then(Value::as_str);
        super::digest(digest.ok_or_else(|| format!("the build record has no digest of {name}"))?)
    };
    let source = SourceRecord {
        record_sha256: sha(record),
        commit: commit.to_owned(),
        tree: tree.to_owned(),
        signer: signer.to_owned(),
        features_sha256: sha(features),
        seat_signer_sha256: program(SEAT_SIGNER)?,
        cut_run_sha256: program(CUT_RUN)?,
        verify_history_sha256: program(HISTORY)?,
        cut_transactions_sha256: program(TRANSACTIONS)?,
    };
    source.check()?;
    Ok(source)
}

pub(super) fn decode<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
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

fn check_review(review: &[u8], digests: [[u8; 32]; 6]) -> Result<()> {
    let mut expected = String::new();
    for (name, digest) in [IMAGE, BUILD, SELECTION, DEFINITIONS, RECORD, FEATURES]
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
// of this verifier. The other PQ launcher contains the same text. Only the independently
// reviewed whole-image digest binds the actual binary. Never grant approval based on executable strings.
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
    if !(1..=MAX_IMAGE).contains(&length) || !object_id(commit) {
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
        return Err("validator contents do not match the reviewed Taira launcher build".into());
    }
    Ok(hash.finalize().into())
}

pub(super) fn prepare(directory: &PrivateDirectory) -> Result<Vec<u8>> {
    directory.revalidate()?;
    let review = directory.read(REVIEW, 1024)?;
    let source = directory.read(BUILD, 64 << 10)?;
    let selection_bytes = directory.read(SELECTION, 8 << 20)?;
    let definitions = directory.read(DEFINITIONS, 64 << 20)?;
    let record = directory.read(RECORD, 1 << 20)?;
    let features = directory.read(FEATURES, 4 << 20)?;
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
    let source_record = source_record(
        &record,
        &features,
        &build.git_commit_sha,
        &build.target_triple,
        image_sha256,
        image_size,
    )?;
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
            source_record.record_sha256,
            source_record.features_sha256,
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
        source: source_record,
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

/// The rules that one release was approved to run.
#[derive(PartialEq, Eq)]
pub(super) struct Rules {
    pub(super) selection: RootSelectionV1,
    pub(super) published: Definitions,
}

/// Read the rules that an approved descriptor names from the package of that release.
pub(super) fn rules(directory: &PrivateDirectory, approved: &[u8]) -> Result<Rules> {
    let release: Release = decode(approved)?;
    let selection = directory.read(SELECTION, 8 << 20)?;
    let definitions = directory.read(DEFINITIONS, 64 << 20)?;
    directory.revalidate()?;
    if sha(&selection) != release.selection_sha256 || sha(&definitions) != release.published_sha256
    {
        return Err("runtime rules differ from the approved release".into());
    }
    Ok(Rules {
        selection: decode(&selection)?,
        published: decode(&definitions)?,
    })
}

/// Require that this build runs these rules completely.
pub(super) fn supports(rules: &Rules) -> Result<()> {
    check_runtime(release_catalog()?, &rules.selection, &rules.published).map(drop)
}

/// Compare support with the exact runtime profile of the reviewed validator.
pub(super) fn runtime_digest(approved: &[u8]) -> Result<[u8; 32]> {
    Ok(decode::<Release>(approved)?.runtime_release)
}

/// Digests of the exact executable and its source manifest. Unlike the whole descriptor
/// they do not depend on the cut, so an author can consent to them before it is fixed.
pub(super) fn identity(approved: &[u8]) -> Result<([u8; 32], [u8; 32])> {
    let release = Release::open(approved)?;
    Ok((release.image_sha256, release.build_sha256))
}

/// The build record and signed source that an approved descriptor names.
pub(super) fn source(approved: &[u8]) -> Result<SourceRecord> {
    Ok(Release::open(approved)?.source)
}

/// Refuse if `program`, the SHA-256 of the running program, is not the State converter that the
/// descriptor names. Everything that people sign, and every assembly of their signatures, must
/// come from the program of the release. The same check in `taira-cut-run` protects the votes.
///
/// This finds a mix-up. It proves nothing about a hostile program, which can leave the check out:
/// compare the file before its start too.
pub(super) fn check_program(approved: &[u8], program: [u8; 32]) -> Result<()> {
    let expected = source(approved)?.verify_history_sha256;
    if program == expected {
        return Ok(());
    }
    Err(format!(
        "this program is not the State converter of the release, so it makes nothing that people \
         sign.\n  the release names  {}\n  this program has   {}\nNext step: start \
         taira-verify-history from the package of this release, and compare its SHA-256 before",
        hex::encode(expected),
        hex::encode(program)
    )
    .into())
}

/// [`check_program`], except for the two commands of operation 3 that write no request and join
/// no signature: people use them to look at consents before a release is chosen.
pub(super) fn check_action(action: &str, approved: &[u8], program: [u8; 32]) -> Result<()> {
    match action {
        "commission-consent-review" | "commission-dispositions" => Ok(()),
        _ => check_program(approved, program),
    }
}

/// A synthetic source for tests. No such commit, tree, key or record exists.
#[cfg(test)]
fn synthetic_source() -> SourceRecord {
    SourceRecord {
        record_sha256: [10; 32],
        commit: "1".repeat(40),
        tree: "2".repeat(40),
        signer: "A".repeat(40),
        features_sha256: [11; 32],
        seat_signer_sha256: [12; 32],
        cut_run_sha256: [13; 32],
        verify_history_sha256: [14; 32],
        cut_transactions_sha256: [15; 32],
    }
}

/// A synthetic descriptor for tests of the approvals. It describes no executable.
#[cfg(test)]
pub(super) fn example(image: u8, build: u8, selection: u8) -> Vec<u8> {
    let id = |byte| DefinitionId([byte; 32]);
    norito::encode_canonical(&Release {
        network: TAIRA_NETWORK_ID_V1,
        validator: "synthetic".into(),
        image_size: 1,
        image_sha256: [image; 32],
        build_sha256: [build; 32],
        source: synthetic_source(),
        review_sha256: [3; 32],
        runtime_release: [4; 32],
        selection: iroha_data_model::runtime::definition::SelectionId([selection; 32]),
        selection_sha256: [selection; 32],
        published_sha256: [6; 32],
        controllers: id(7),
        keyed_schema: [8; 32],
        stock_selected: false,
    })
    .expect("synthetic release descriptor")
}

/// Rules of an isolated test network and one change that leads to the next rules.
#[cfg(test)]
pub(super) fn two_rules() -> (
    Rules,
    (Rules, iroha_data_model::runtime::lifecycle::ChangeSetV1),
) {
    use iroha_core::runtime::ironwood;
    use iroha_crypto::{Hash, HashOf};
    let network = iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::prehashed([0x25; 32]),
    ));
    let (repaired, mut published) =
        ironwood::taira_repaired_chain(network).expect("synthetic repaired chain");
    let first =
        ironwood::taira_time_ironwood_change_set(network, 100, [0x27; 32], &repaired, &published)
            .expect("first synthetic change")
            .apply(&repaired, &published)
            .expect("first synthetic rules");
    published.extend(first.published);
    let old = Rules {
        selection: first.selection,
        published,
    };
    let (_, change) =
        keyed_state::taira_next_change_set(network, &old.selection, &old.published, 200, [9; 32])
            .expect("second synthetic change");
    let next = change
        .apply(&old.selection, &old.published)
        .expect("second synthetic rules");
    let mut published = old.published.clone();
    published.extend(next.published);
    let new = Rules {
        selection: next.selection,
        published,
    };
    (old, (new, change))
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

    /// Every command that can meet a descriptor, with this program and with another one.
    #[test]
    fn only_the_program_of_the_release_makes_or_assembles_a_request() {
        let release = example(1, 2, 5);
        let (own, other) = ([14; 32], [16; 32]);
        for action in [
            "commission-runtime-request",
            "commission-runtime-assemble",
            "commission-consent-request",
            "commission-consent-assemble",
            "commission-request",
            "commission-approve",
            "a command that somebody adds later",
        ] {
            check_action(action, &release, own).unwrap();
            let said = check_action(action, &release, other)
                .unwrap_err()
                .to_string();
            // Both digests and the next step.
            for part in [
                hex::encode(own),
                hex::encode(other),
                "from the package of this release".to_owned(),
            ] {
                assert!(said.contains(&part), "{action}: {said}");
            }
        }
        for action in ["commission-consent-review", "commission-dispositions"] {
            check_action(action, &release, other).unwrap();
        }
        assert!(check_program(b"no descriptor", own).is_err());
    }

    /// One row of a synthetic build record.
    fn row(name: &str, digest: u8, size: u64) -> String {
        format!(
            r#"{{"name":"{name}","sha256":"{}","size":{size}}}"#,
            hex::encode([digest; 32])
        )
    }

    /// A synthetic build record with these rows after the one of the node.
    fn build_record(commit: &str, target: &str, programs: &[String]) -> String {
        let rows = [&[row(IMAGE, 9, 7)][..], programs].concat().join(",");
        format!(
            r#"{{"artifacts":[{rows}],"commit":"{commit}","cut_run_features_sha256":"{}","profile":"release","resolved_features_sha256":"{}","seat_signer_features_sha256":"{}","signer_fingerprint":"SHA256:{}","source_unchanged":true,"target":"{target}","toolchain_unchanged":true,"tree":"{}"}}"#,
            "0f".repeat(32),
            hex::encode(sha(features(commit, target, 9).as_bytes())),
            "0d".repeat(32),
            "k".repeat(43),
            "2".repeat(40)
        )
    }

    /// The rows of the programs that only this upgrade needs.
    fn programs() -> [String; 4] {
        [
            row(SEAT_SIGNER, 12, 1),
            row(CUT_RUN, 14, 1),
            row(HISTORY, 16, 1),
            row(TRANSACTIONS, 18, 1),
        ]
    }

    #[test]
    fn the_build_record_names_all_programs_of_the_cut_run_or_is_refused() {
        let (commit, target) = ("1".repeat(40), "x86_64-unknown-linux-gnu");
        let list = features(&commit, target, 9);
        let read = |programs: &[String]| {
            source_record(
                build_record(&commit, target, programs).as_bytes(),
                list.as_bytes(),
                &commit,
                target,
                [9; 32],
                7,
            )
        };
        let [signer, run, history, transactions] = programs();
        let found = read(&programs()).unwrap();
        assert_eq!(found.seat_signer_sha256, [12; 32]);
        assert_eq!(found.cut_run_sha256, [14; 32]);
        assert_eq!(found.verify_history_sha256, [16; 32]);
        assert_eq!(found.cut_transactions_sha256, [18; 32]);
        // The order of the rows says nothing. The name finds the row.
        assert_eq!(
            read(&[
                transactions.clone(),
                history.clone(),
                run.clone(),
                signer.clone()
            ])
            .unwrap()
            .verify_history_sha256,
            [16; 32]
        );
        let once = |name: &str| format!("the build record must list {name} exactly once");
        let without = |text: &str| history.replacen(text, "", 1);
        for (rows, reason) in [
            // A release without one of the three is no release.
            (
                vec![signer.clone(), run.clone(), transactions],
                once(HISTORY),
            ),
            (
                vec![signer.clone(), run.clone(), history.clone()],
                once(TRANSACTIONS),
            ),
            (vec![signer.clone(), history.clone()], once(CUT_RUN)),
            (vec![signer.clone()], once(CUT_RUN)),
            (
                vec![
                    signer.clone(),
                    run.clone(),
                    history.clone(),
                    row(TRANSACTIONS, 18, 0),
                ],
                format!("the build record has no size of {TRANSACTIONS}"),
            ),
            // A second row with another digest must not hide behind the first one.
            (
                vec![
                    signer.clone(),
                    run.clone(),
                    history.clone(),
                    row(HISTORY, 17, 1),
                ],
                once(HISTORY),
            ),
            (
                vec![signer.clone(), run.clone(), row(HISTORY, 16, 0)],
                format!("the build record has no size of {HISTORY}"),
            ),
            (
                vec![signer.clone(), run.clone(), without(r#","size":1"#)],
                format!("the build record has no size of {HISTORY}"),
            ),
            (
                vec![
                    signer.clone(),
                    run.clone(),
                    history.replacen("sha256", "digest", 1),
                ],
                format!("the build record has no digest of {HISTORY}"),
            ),
            (
                vec![signer, run, row(HISTORY, 0, 1), row(TRANSACTIONS, 18, 1)],
                "release descriptor names no authenticated source".to_owned(),
            ),
        ] {
            let error = read(&rows).unwrap_err().to_string();
            assert!(error.contains(&reason), "{reason}: {error}");
        }
    }

    #[test]
    fn the_build_record_must_name_this_commit_and_this_executable() {
        let (commit, target) = ("1".repeat(40), "x86_64-unknown-linux-gnu");
        let own = row(IMAGE, 9, 7);
        let record = build_record(&commit, target, &programs());
        let features = features(&commit, target, 9);
        let read = |text: &str| {
            source_record(
                text.as_bytes(),
                features.as_bytes(),
                &commit,
                target,
                [9; 32],
                7,
            )
        };
        let found = read(&record).unwrap();
        assert_eq!(found.record_sha256, sha(record.as_bytes()));
        assert_eq!(found.features_sha256, sha(features.as_bytes()));
        assert_eq!(found.seat_signer_sha256, [12; 32]);
        assert_eq!(found.cut_run_sha256, [14; 32]);
        assert_eq!(found.tree, "2".repeat(40));
        assert_eq!(found.signer, format!("SHA256:{}", "k".repeat(43)));

        // The executable was built from another commit, or is another file.
        let other = |commit: &str, image: u8, size| {
            let features = self::features(commit, target, image);
            source_record(
                record.as_bytes(),
                features.as_bytes(),
                commit,
                target,
                [image; 32],
                size,
            )
            .is_err()
        };
        assert!(!other(&commit, 9, 7));
        assert!(other(&"3".repeat(40), 9, 7));
        assert!(other(&commit, 8, 7));
        assert!(other(&commit, 9, 8));

        let twice = format!("[{own},{own},");
        let long = format!(r#""tree":"{}""#, "2".repeat(41));
        for (from, to) in [
            (commit.as_str(), "4444444444444444444444444444444444444444"),
            (target, "aarch64-unknown-linux-gnu"),
            (r#""profile":"release""#, r#""profile":"dev""#),
            (r#""source_unchanged":true"#, r#""source_unchanged":false"#),
            (r#""toolchain_unchanged":true,"#, ""),
            ("SHA256:k", "SHA256:!"),
            (r#""name":"iroha3d_taira""#, r#""name":"iroha3d_pq""#),
            (&format!("[{own},"), &twice),
            (r#""name":"taira-seat-sign""#, r#""name":"iroha""#),
            (r#""sha256":"0c"#, r#""sha256":"zz"#),
            (r#""name":"taira-cut-run""#, r#""name":"iroha""#),
            (r#""sha256":"0e"#, r#""sha256":"zz"#),
            (r#""name":"taira-verify-history""#, r#""name":"iroha""#),
            (r#""sha256":"10"#, r#""sha256":"zz"#),
            (r#""name":"taira-cut-transactions""#, r#""name":"iroha""#),
            (r#""sha256":"12"#, r#""sha256":"zz"#),
            (
                r#"cut_run_features_sha256":"0f"#,
                r#"cut_run_features_sha256":"0"#,
            ),
            (
                r#"resolved_features_sha256":""#,
                r#"resolved_features_sha256":"0"#,
            ),
            (r#"seat_signer_features_sha256"#, "other"),
            (r#"cut_run_features_sha256"#, "other"),
            (&format!(r#""tree":"{}""#, "2".repeat(40)), &long),
            // A repeated field must not hide the first one.
            (r#""profile""#, r#""commit":"x","profile""#),
        ] {
            let changed = record.replacen(from, to, 1);
            assert_ne!(changed, record, "{from}");
            assert!(read(&changed).is_err(), "{from}");
        }
    }

    /// A synthetic feature list of one build.
    fn features(commit: &str, target: &str, image: u8) -> String {
        format!(
            "commit {commit}\ntarget {target}\nexecutable {}\niroha_core 2.0.0 telemetry\niroha_data_model 2.0.0 -\nirohad 2.0.0 default,telemetry\n",
            hex::encode([image; 32])
        )
    }

    #[test]
    fn a_release_with_test_fixtures_or_an_incomplete_list_is_refused() {
        let (commit, target) = ("1".repeat(40), "x86_64-unknown-linux-gnu");
        let good = features(&commit, target, 9);
        let check = |list: &str| check_features(list.as_bytes(), &commit, target, [9; 32]);
        check(&good).unwrap();
        for (from, to, reason) in [
            (
                "2.0.0 telemetry\n",
                "2.0.0 iroha-core-tests,telemetry\n",
                "test fixtures",
            ),
            (
                "model 2.0.0 -\n",
                "model 2.0.0 test-fixtures\n",
                "test fixtures",
            ),
            // The node with the part that only the run program may have.
            (
                "2.0.0 telemetry\n",
                "2.0.0 taira-cut,telemetry\n",
                "the part of taira-cut-run",
            ),
            (
                "iroha_core 2.0.0 telemetry\n",
                "iroha_core 2.0.0 taira-cut\niroha_core 2.0.0 telemetry\n",
                "the part of taira-cut-run",
            ),
            // Cargo compiled the package twice, once with the test-only part.
            (
                "iroha_data_model 2.0.0 -\n",
                "iroha_data_model 2.0.0 -\niroha_data_model 2.0.0 a,test-fixtures\n",
                "test fixtures",
            ),
            ("iroha_core 2.0.0 telemetry\n", "", "incomplete"),
            ("iroha_data_model 2.0.0 -\n", "", "incomplete"),
            ("default,telemetry", "telemetry,default", "invalid row"),
            ("iroha_core", "zz", "invalid row"),
            ("irohad 2.0.0", "irohad", "invalid row"),
            ("commit 1", "commit 2", "another build"),
            ("target x86_64", "target aarch64", "another build"),
            ("executable 09", "executable 08", "another build"),
        ] {
            let changed = good.replacen(from, to, 1);
            assert_ne!(changed, good, "{from}");
            let error = check(&changed).unwrap_err().to_string();
            assert!(error.contains(reason), "{from}: {error}");
        }
        assert!(check(good.trim_end()).is_err());
        assert!(check("").is_err());
    }

    #[test]
    fn a_feature_named_after_tests_is_refused_in_every_package() {
        let (commit, target) = ("1".repeat(40), "x86_64-unknown-linux-gnu");
        let good = features(&commit, target, 9);
        let check = |row: &str| {
            let list = if row.starts_with("group") {
                good.replacen("iroha_core ", &format!("{row}\niroha_core "), 1)
            } else {
                format!("{good}{row}\n")
            };
            check_features(list.as_bytes(), &commit, target, [9; 32])
        };
        for (row, name) in [
            ("tokio 1.54.1 fs,test-util", "tokio/test-util"),
            ("soranet_pq 2.0.0 test-vectors", "soranet_pq/test-vectors"),
            ("ivm 2.0.0 ivm_zk_tests", "ivm/ivm_zk_tests"),
            ("mv 2.0.0 test", "mv/test"),
            ("zk 2.0.0 kagemusha-simulator", "zk/kagemusha-simulator"),
            ("sumeragi 2.0.0 sim", "sumeragi/sim"),
            ("model 2.0.0 a,fault_injection", "model/fault_injection"),
            // The exception names one feature of one package.
            ("group 0.13.0 test", "group/test"),
            ("group_ec 0.13.0 tests", "group_ec/tests"),
        ] {
            let error = check(row).unwrap_err().to_string();
            assert_eq!(
                error,
                format!("the release contains {name}, only for tests"),
                "{row}"
            );
        }
        for row in [
            "group 0.13.0 alloc,tests",
            "norito 2.0.0 attestation,latest,simd,simd-accel,testament",
            "tokio 1.54.1 -",
        ] {
            check(row).unwrap();
        }
    }

    #[test]
    fn a_fingerprint_is_complete() {
        for good in [
            "A".repeat(40),
            "0".repeat(64),
            format!("SHA256:{}", "+".repeat(43)),
        ] {
            assert!(fingerprint(&good), "{good}");
        }
        for bad in [
            "A".repeat(16),
            "a".repeat(40),
            format!("SHA256:{}", "A".repeat(42)),
        ] {
            assert!(!fingerprint(&bad), "{bad}");
        }
    }

    #[test]
    fn review_binds_each_exact_file_and_order() {
        let hashes = [[1; 32], [2; 32], [3; 32], [4; 32], [5; 32], [6; 32]];
        let rows = format!(
            "{}  iroha3d_taira\n{}  source.manifest\n{}  runtime-selection.norito\n{}  runtime-definitions.norito\n{}  result.json\n{}  resolved-features.txt\n",
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "04".repeat(32),
            "05".repeat(32),
            "06".repeat(32)
        );
        check_review(rows.as_bytes(), hashes).unwrap();
        for i in 0..6 {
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
            source: synthetic_source(),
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
