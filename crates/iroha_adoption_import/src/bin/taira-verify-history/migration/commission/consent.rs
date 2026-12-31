//! Consent of an original contract author to one supplied image, for one release.
//!
//! This upgrade converts no program. A contract keeps running only if its author supplies
//! a complete image, built from source for this release, and signs for exactly that image.
//! The author signs two messages. One is the manifest that the image itself yields, which
//! the ledger stores. The other is the consent below. It names the original, the image,
//! the release and the state in which the image may be installed. Both are required.
//!
//! No cut depends on an author. A contract without a verified consent keeps its address,
//! owner, state and exact program, and every call to it is refused. The validators
//! approve that choice for each original in the `disposition` table.
//!
//! An author signs before the network stops. The message therefore names the contract
//! bindings that the author reviewed and a window of source heights and times. It does
//! not name the cut block. Only the four validators fix the block, in their runtime,
//! release and migration signatures. Admission reads the bindings again from the
//! authenticated source at the cut and refuses any difference. A consent expires with
//! the cut.
use super::{
    Cut, PrivateDirectory, Result, every_row, lists::List, own_record, page_head, publish, release,
};
use crate::migration::producer::native::reconstruct::parts;
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_crypto::{Algorithm, Hash, PublicKey, Signature};
use iroha_data_model::smart_contract::{
    ContractAddress, ContractArtifactId, contract_code_hash,
    manifest::{ContractManifest, ManifestProvenance},
};
use norito::json::{self, JsonKeyCodec as _};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

const DOMAIN: &[u8] = b"iroha:taira:original-author-consent-to-supplied-image:v1\0";
/// Canonical signed record of every author who supplied an image.
pub(super) const RECORD: &str = "author-release-consents.norito";
/// Bounded size of the installed record. It repeats the address and the complete owner of every
/// binding, and any account can bind more addresses to a published program.
pub(super) const RECORD_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
/// Optional private directory with images that authors supplied, named `<original>.to`.
/// `<original>` is the SHA-256 of the original's exact source manifest row.
const SUPPLIED: &str = "supplied-images";
const IMAGE_LIMIT: usize = 16 << 20;
const MAX_ORIGINALS: usize = 256;
const MAX_WINDOW: u64 = 1_000;
const MAX_WINDOW_MS: u64 = 14 * 24 * 60 * 60 * 1_000;
/// Contracts and stored programs at the source that the authors reviewed. A later review
/// compares them. This file grants nothing.
const CONTRACT_SET: &str = "contract-set.norito";
/// It has one entry for each published program and each address of the old State.
const CONTRACT_SET_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
const ED25519_SIGNATURE: usize = 64;
/// Suffixes of the two signature files for one original.
const SIGNATURES: [&str; 2] = ["sig", "manifest.sig"];

/// Inclusive source heights and source block times at which a consent may be used.
/// Both limits apply: an idle chain advances slowly, a busy one quickly.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaConsentWindowV1")]
pub(super) struct Window {
    first: u64,
    last: u64,
    from_ms: u64,
    until_ms: u64,
}

impl Window {
    /// Bound a window. An unlimited consent is never admissible.
    fn new(first: u64, last: u64, from_ms: u64, until_ms: u64) -> Result<Self> {
        if first == 0
            || from_ms == 0
            || last.checked_sub(first).is_none_or(|n| n >= MAX_WINDOW)
            || until_ms
                .checked_sub(from_ms)
                .is_none_or(|n| n > MAX_WINDOW_MS)
        {
            return Err("invalid or excessive consent window".into());
        }
        Ok(Self {
            first,
            last,
            from_ms,
            until_ms,
        })
    }

    /// Parse FIRST, LAST and UNTIL_MS. The time starts with the reviewed source block.
    pub(super) fn parse(limits: &[String], reviewed: &Contracts) -> Result<Self> {
        let [first, last, until_ms] = limits else {
            return Err("expected two source heights and an end time in Unix milliseconds".into());
        };
        Self::new(
            first.parse()?,
            last.parse()?,
            reviewed.time_ms,
            until_ms.parse()?,
        )
    }
}

/// One deployed address whose active or suspended code is an original artifact.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContractBindingV1")]
pub(super) struct Binding {
    pub(super) address: String,
    /// Exact source text of the owner.
    pub(super) owner: String,
    pub(super) revision: u64,
    /// False while the contract is suspended.
    pub(super) active: bool,
    /// Digest of the complete source lifecycle record.
    pub(super) lifecycle_sha256: [u8; 32],
}

/// One stored original program.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaOriginalProgramV1")]
pub(super) struct Program {
    pub(super) code_sha256: [u8; 32],
    pub(super) code_bytes: u64,
    pub(super) manifest_row_sha256: [u8; 32],
    /// Signer of the source manifest. A program without one has no author to ask.
    pub(super) author: Option<PublicKey>,
    /// The predecessor release still executes this program format.
    pub(super) executes: bool,
}

/// The one accepted origin of a replacement image. The signed value names it, so that no
/// reader can take the image for the result of a conversion.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaImageProductionV1")]
pub(super) enum Production {
    /// The author supplied the complete image and alone vouches for its behavior.
    SuppliedByAuthor,
}

/// Plain digest and length of the image, which a signer can check by hand.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSuppliedImageV1")]
pub(super) struct Replacement {
    /// Content identity under which the ledger stores the image.
    pub(super) target: ContractArtifactId,
    pub(super) production: Production,
    pub(super) sha256: [u8; 32],
    pub(super) bytes: u64,
}

/// Every address of each artifact, in address order.
type Bindings = BTreeMap<ContractArtifactId, Vec<Binding>>;
/// Every stored program, bound or not.
type Stored = BTreeMap<ContractArtifactId, Program>;
/// Images that authors supplied, by original row digest.
pub(super) type Supplied = BTreeMap<[u8; 32], Image>;

/// One complete image that an author supplied, admitted by this release.
#[derive(Clone)]
pub(super) struct Image {
    pub(super) code: Vec<u8>,
    /// The unsigned manifest that admission derived from the image.
    manifest: ContractManifest,
}

impl Image {
    /// Admit the image under the ordinary contract profile of this release. That fixes the
    /// current ABI hash.
    fn admit(code: Vec<u8>) -> Result<Self> {
        let profile = ivm_abi::IvmProfileId::C10_ABI_V1;
        let admitted = ivm_artifact_admission::verify_contract_artifact(&code)
            .map_err(|error| format!("supplied image is not admissible: {error}"))?;
        if admitted.profile != profile
            || admitted.abi_hash != Hash::prehashed(profile.abi_hash())
            || admitted.code_hash != contract_code_hash(&code)
        {
            return Err("supplied image is not built for this release".into());
        }
        if admitted.manifest.provenance.is_some() {
            return Err("derived manifest already carries a signature".into());
        }
        Ok(Self {
            manifest: admitted.manifest,
            code,
        })
    }

    /// The exact message that the author signs for the ledger's manifest.
    fn manifest_payload(&self) -> Result<Vec<u8>> {
        Ok(norito::encode_canonical(
            &self.manifest.signature_payload(),
        )?)
    }
}

/// The contract set and block time of one authenticated source.
pub(super) struct Contracts {
    time_ms: u64,
    pub(super) bindings: Bindings,
    /// Every published program. A program without a manifest is not here, see [`contracts`].
    pub(super) stored: Stored,
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaReviewedBindingV1")]
struct BoundRow {
    artifact: ContractArtifactId,
    binding: Binding,
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaReviewedProgramV1")]
struct ProgramRow {
    artifact: ContractArtifactId,
    program: Program,
}

/// Contracts and programs in artifact order, as kept beside the consents.
#[derive(PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaReviewedContractSetV1")]
struct ContractSet {
    bound: Vec<BoundRow>,
    stored: Vec<ProgramRow>,
}

impl Contracts {
    fn set(&self) -> ContractSet {
        let mut bound = Vec::new();
        for (artifact, rows) in &self.bindings {
            bound.extend(rows.iter().cloned().map(|binding| BoundRow {
                artifact: *artifact,
                binding,
            }));
        }
        let stored = self
            .stored
            .iter()
            .map(|(artifact, program)| ProgramRow {
                artifact: *artifact,
                program: program.clone(),
            })
            .collect();
        ContractSet { bound, stored }
    }
}

/// One original, its author and every input that the author's consent fixes.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaAuthorReleaseConsentV1")]
struct Consent {
    network: [u8; 32],
    author: PublicKey,
    source: ContractArtifactId,
    /// The original program and the exact source row of its manifest.
    program: Program,
    replacement: Replacement,
    manifest_payload_sha256: [u8; 32],
    release_image_sha256: [u8; 32],
    release_build_sha256: [u8; 32],
    bindings: Vec<Binding>,
    window: Window,
}

impl Consent {
    fn original(&self) -> [u8; 32] {
        self.program.manifest_row_sha256
    }
}

#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSignedAuthorReleaseConsentV1")]
struct Signed {
    consent: Consent,
    signature: Signature,
    manifest_signature: Signature,
}

/// One unsigned consent and the manifest message that the same author signs.
struct Prepared {
    consent: Consent,
    manifest: Vec<u8>,
}

/// A consent that verified against this seat's own source and release.
pub(super) struct Verified {
    pub(super) replacement: Replacement,
    pub(super) code: Vec<u8>,
    /// The derived manifest with the author's signature, as the ledger must store it.
    pub(super) manifest: ContractManifest,
    /// Digest of the author's complete consent message.
    pub(super) consent_sha256: [u8; 32],
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn frame(consent: &Consent) -> Result<Vec<u8>> {
    Ok(norito::encode_canonical_with_prefix(consent, DOMAIN)?)
}

/// Signer of a stored manifest row, if it has one.
fn author(manifest: &str) -> Result<Option<PublicKey>> {
    let split = |raw| parts(raw).map_err(|c| format!("invalid source manifest ({c})"));
    let manifest = split(manifest)?;
    let provenance = manifest.get("provenance").map_or("null", |raw| raw.trim());
    if provenance == "null" {
        return Ok(None);
    }
    let provenance = split(provenance)?;
    let signer = provenance
        .get("signer")
        .ok_or("incomplete source manifest")?;
    Ok(Some(json::from_str(signer)?))
}

/// Read every published program, every deployed address and the block time from an
/// authenticated source.
///
/// Any account of the old network could store a program without a manifest, and no address could
/// use it: the old release asked for the manifest first, and it never removed one. Such a program
/// stays in the archive. It has no author to ask and gets no decision, so it is left out here.
/// Every other difference between the two tables is refused.
pub(super) fn contracts(source: &str) -> Result<Contracts> {
    // A function, because the rows of one loop turn live shorter than the tables.
    fn split(raw: &str) -> Result<BTreeMap<&str, std::borrow::Cow<'_, str>>> {
        Ok(every_row(raw).map_err(|why| format!("invalid source contract table ({why})"))?)
    }
    let state = split(source)?;
    let tip = split(
        state
            .get("native_execution_tip")
            .ok_or("missing source execution tip")?,
    )?;
    let tip = split(tip.get("blocks").ok_or("missing source execution tip")?)?;
    let time_ms = json::from_str(tip.get("creation_time_ms").ok_or("missing block time")?)?;
    let world = split(state.get("world").ok_or("missing source World")?)?;
    let table = |name: &str| -> Result<_> {
        let table = split(world.get(name).ok_or("missing source contract table")?)?;
        Ok(table
            .get("blocks")
            .ok_or("missing source contracts")?
            .clone())
    };
    let (codes, manifests) = (table("contract_code")?, table("contract_manifests")?);
    let (codes, manifests) = (split(&codes)?, split(&manifests)?);
    if let Some(key) = manifests.keys().find(|key| !codes.contains_key(*key)) {
        return Err(format!("the program of the stored manifest {key} is missing").into());
    }
    let mut stored = Stored::new();
    let mut unpublished = BTreeSet::new();
    for (key, raw) in codes {
        let artifact = ContractArtifactId::decode_json_key(key)?;
        if !manifests.contains_key(key) {
            unpublished.insert(artifact);
            continue;
        }
        let code: Vec<u8> = json::from_str(&raw)?;
        if contract_code_hash(&code) != artifact.code_hash {
            return Err("stored program differs from its identity".into());
        }
        let program = Program {
            code_sha256: sha(&code),
            code_bytes: code.len().try_into()?,
            manifest_row_sha256: sha(manifests[key].as_bytes()),
            author: author(&manifests[key])?,
            // Older formats have a longer header. The predecessor refuses every call to them.
            executes: code.get(48..52) == Some(b"CNTR"),
        };
        stored.insert(artifact, program);
    }
    let mut bindings = Bindings::new();
    let addresses = table("contract_subject_bindings")?;
    for (name, raw) in split(&addresses)? {
        let address: ContractAddress = name.parse()?;
        if address.as_ref() != name {
            return Err("noncanonical contract address".into());
        }
        let row = split(&raw)?;
        let lifecycle = split(row.get("lifecycle").ok_or("missing contract lifecycle")?)?;
        let field = |name: &str| lifecycle.get(name).ok_or("incomplete contract lifecycle");
        let active: Option<Hash> = json::from_str(field("active_code_hash")?)?;
        let retained: Option<Hash> = json::from_str(field("retained_code_hash")?)?;
        // An address that never held code belongs to no artifact.
        let Some(code) = active.or(retained) else {
            continue;
        };
        let artifact = ContractArtifactId::for_address(&address, code)?;
        if !stored.contains_key(&artifact) {
            let why = if unpublished.contains(&artifact) {
                "has no manifest"
            } else {
                "is not stored"
            };
            return Err(format!(
                "the contract {name} holds a program that {why}: {}",
                artifact.code_hash
            )
            .into());
        }
        bindings.entry(artifact).or_default().push(Binding {
            address: name.to_owned(),
            owner: field("owner")?.to_string(),
            revision: json::from_str(field("revision")?)?,
            active: active.is_some(),
            lifecycle_sha256: sha(raw.as_bytes()),
        });
    }
    for rows in bindings.values_mut() {
        rows.sort_by(|a, b| a.address.cmp(&b.address));
    }
    // Two source tables record the active addresses. They must agree.
    let mut active = BTreeMap::new();
    for (artifact, rows) in &bindings {
        for row in rows.iter().filter(|row| row.active) {
            active.insert(row.address.as_str(), artifact.code_hash);
        }
    }
    let instances = table("contract_instances")?;
    let instances = split(&instances)?;
    let agrees = |(address, raw): (&&str, &std::borrow::Cow<'_, str>)| {
        json::from_str::<Hash>(raw).is_ok_and(|code| active.get(address) == Some(&code))
    };
    if instances.len() != active.len() || !instances.iter().all(agrees) {
        return Err("contract instances differ from their lifecycle records".into());
    }
    Ok(Contracts {
        time_ms,
        bindings,
        stored,
    })
}

fn original(text: &str) -> Result<[u8; 32]> {
    let digest: [u8; 32] = hex::decode(text)?
        .try_into()
        .map_err(|_| "invalid original identity")?;
    if hex::encode(digest) != text {
        return Err("noncanonical original identity".into());
    }
    Ok(digest)
}

/// Read and admit the images that authors supplied, if there are any.
pub(super) fn supplied(local: &Path) -> Result<Supplied> {
    let path = local.join(SUPPLIED);
    let mut images = Supplied::new();
    if !path.try_exists()? {
        return Ok(images);
    }
    let dir = PrivateDirectory::open(&path)?;
    for name in dir.entries(MAX_ORIGINALS)? {
        let name = name.to_str().ok_or("invalid supplied image name")?;
        let id = name
            .strip_suffix(".to")
            .ok_or("invalid supplied image name")?;
        images.insert(
            original(id)?,
            Image::admit(dir.read(name, IMAGE_LIMIT)?.to_vec())?,
        );
    }
    dir.revalidate()?;
    Ok(images)
}

/// Everything that one seat derives for itself before it reads any consent.
pub(super) struct Local<'a> {
    pub(super) donor: &'a Cut,
    pub(super) release: &'a [u8],
    pub(super) contracts: &'a Contracts,
    pub(super) supplied: &'a Supplied,
}

/// Derive the consent for one supplied image from this seat's own source and release.
fn prepare(
    local: &Local<'_>,
    window: Window,
    original: &[u8; 32],
    image: &Image,
) -> Result<Prepared> {
    let find = |id: &[u8; 32]| {
        let mut programs = local.contracts.stored.iter();
        programs.find(|(_, program)| program.manifest_row_sha256 == *id)
    };
    let (source, program) = find(original).ok_or("supplied image for an unknown original")?;
    let bindings = local.contracts.bindings.get(source);
    let bindings = bindings.ok_or("supplied image for a program that no address uses")?;
    let author = program.author.clone();
    let author = author.ok_or("the original names no author who could sign")?;
    if author.try_algorithm().ok() != Some(Algorithm::Ed25519) {
        return Err("unexpected original author key type".into());
    }
    let target = ContractArtifactId::new(source.dataspace_id, contract_code_hash(&image.code));
    // The ledger keeps one signed manifest for each image, so an image has one author.
    let foreign = |(id, other): (&[u8; 32], &Image)| {
        other.code == image.code
            && find(id).is_none_or(|(_, program)| program.author.as_ref() != Some(&author))
    };
    if local.contracts.stored.contains_key(&target) || local.supplied.iter().any(foreign) {
        return Err("supplied image already belongs to another program or author".into());
    }
    let (release_image_sha256, release_build_sha256) = release::identity(local.release)?;
    let manifest = image.manifest_payload()?;
    Ok(Prepared {
        consent: Consent {
            network: local.donor.network,
            author,
            source: *source,
            program: program.clone(),
            replacement: Replacement {
                target,
                production: Production::SuppliedByAuthor,
                sha256: sha(&image.code),
                bytes: image.code.len().try_into()?,
            },
            manifest_payload_sha256: sha(&manifest),
            release_image_sha256,
            release_build_sha256,
            bindings: bindings.clone(),
            window,
        },
        manifest,
    })
}

/// Derive the consents for all supplied images, in the order of the original identities.
fn prepared(local: &Local<'_>, window: Window) -> Result<Vec<Prepared>> {
    let mut requests = Vec::with_capacity(local.supplied.len());
    for (original, image) in local.supplied {
        requests.push(prepare(local, window, original, image)?);
    }
    Ok(requests)
}

/// UTC text of a Unix time, for people who read a request.
fn utc(ms: u64) -> String {
    let (days, seconds) = (ms / 86_400_000, ms / 1_000 % 86_400);
    // Civil date from days, with years that start in March.
    let shifted = days + 719_468;
    let (era, day) = (shifted / 146_097, shifted % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, carry) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{:04}-{month:02}-{date:02} {:02}:{:02}:{:02} UTC",
        year + era * 400 + carry,
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// What the author must know about the storage of his contract (ruling 73). The sentence has no
/// number: a stranger can write one more such row in the last block, and that must not void the
/// consent. [`review`] and the page of operation 2 have the numbers.
const UNREAD: [&str; 2] = [
    "Rows of your contract that no rule can convert go on byte for byte, under the old account names.",
    "The list names them.",
];

/// Describe one signing message in plain words, from the same values that it contains.
fn explain(consent: &Consent, message: &[u8]) -> Result<String> {
    let id = hex::encode(consent.original());
    let mut text = page_head("author", sha(message)) + "\n";
    writeln!(
        text,
        "REQUEST TO THE AUTHOR OF ONE TAIRA CONTRACT PROGRAM\n"
    )?;
    writeln!(text, "Your key:          {}", consent.author)?;
    writeln!(text, "Original request:  {id}")?;
    writeln!(text, "Files to sign:     {id}.bin")?;
    writeln!(text, "  SHA-256          {}", hex::encode(sha(message)))?;
    writeln!(text, "                   {id}.manifest.bin")?;
    writeln!(
        text,
        "  SHA-256          {}\n",
        hex::encode(consent.manifest_payload_sha256)
    )?;
    writeln!(text, "Contract addresses that use this program now:")?;
    for row in &consent.bindings {
        let state = if row.active { "active" } else { "suspended" };
        writeln!(
            text,
            "  {} ({state}, revision {})",
            row.address, row.revision
        )?;
        writeln!(text, "    owner {}", row.owner)?;
    }
    writeln!(text, "\nOld program: {}", consent.source.code_hash)?;
    writeln!(
        text,
        "  {} bytes, SHA-256 {}",
        consent.program.code_bytes,
        hex::encode(consent.program.code_sha256)
    )?;
    let image = &consent.replacement;
    writeln!(text, "New program: {}", image.target.code_hash)?;
    writeln!(
        text,
        "  The image that you supplied: {} bytes, SHA-256 {}.\n  Nobody else has shown that it behaves like the old program.",
        image.bytes,
        hex::encode(image.sha256)
    )?;
    writeln!(text, "\nIf you sign and the validators accept it:")?;
    writeln!(
        text,
        "  The addresses above run your new program after the upgrade. Addresses, owner and stored data stay."
    )?;
    for line in UNREAD {
        writeln!(text, "  {line}")?;
    }
    writeln!(text, "If you do not sign:")?;
    writeln!(
        text,
        "  Addresses, owner, stored data and the old program stay, but every call is refused after the upgrade."
    )?;
    writeln!(
        text,
        "  To run it again you later deploy a program built for the new release and bind it to the same\n  address, with your own ordinary transactions. This request cannot be used after the upgrade."
    )?;
    let today = if consent.program.executes {
        "  The network runs this program today, so without your signature it stops working."
    } else {
        "  The network already refuses every call to this program today, so nothing gets worse."
    };
    writeln!(text, "{today}")?;
    writeln!(
        text,
        "\nThe first signature, for {id}.bin, is valid only for:"
    )?;
    writeln!(
        text,
        "  network            {}",
        hex::encode(consent.network)
    )?;
    writeln!(
        text,
        "  release program    SHA-256 {}",
        hex::encode(consent.release_image_sha256)
    )?;
    writeln!(
        text,
        "  release source     SHA-256 {}",
        hex::encode(consent.release_build_sha256)
    )?;
    let window = consent.window;
    writeln!(
        text,
        "  last old block     {} to {}, made between {} and {}",
        window.first,
        window.last,
        utc(window.from_ms),
        utc(window.until_ms)
    )?;
    writeln!(
        text,
        "  the owner, revision and state of the addresses exactly as listed above"
    )?;
    // The manifest and its signature are an ordinary artifact of a program for this ABI.
    writeln!(
        text,
        "The second signature, for {id}.manifest.bin, is the ordinary author signature of the new\n\
         program's manifest. It names no network and no date, and it can be used wherever exactly\n\
         this program is deployed."
    )?;
    Ok(text)
}

/// Publish the two signing messages and one explanation for each supplied image.
/// The source may precede the cut. The window must not have started before it.
pub(super) fn request(local: &Local<'_>, window: Window, output: &Path) -> Result<()> {
    if window.first < local.donor.height {
        return Err("consent window starts before the reviewed source".into());
    }
    let requests = prepared(local, window)?;
    let mut files = Vec::with_capacity(3 * requests.len());
    let mut requested = BTreeSet::new();
    for request in &requests {
        let consent = &request.consent;
        let id = hex::encode(consent.original());
        let message = frame(consent)?;
        println!(
            "consent original={id} author={} addresses={} executes_today={} request_sha256={}",
            consent.author,
            consent.bindings.len(),
            consent.program.executes,
            hex::encode(sha(&message))
        );
        requested.insert(consent.source);
        files.push((
            format!("{id}.txt"),
            explain(consent, &message)?.into_bytes(),
        ));
        files.push((format!("{id}.bin"), message));
        files.push((format!("{id}.manifest.bin"), request.manifest.clone()));
    }
    for (artifact, rows) in &local.contracts.bindings {
        if !requested.contains(artifact) {
            println!(
                "NO IMAGE for the contract at {}: code={} executes_today={}, calls will be refused",
                rows[0].address, artifact.code_hash, local.contracts.stored[artifact].executes
            );
        }
    }
    let files: Vec<_> = files
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    publish(output, &files)?;
    println!(
        "consent_requests={} reviewed_source={} heights={}..={} until_ms={} authorized=false",
        requests.len(),
        local.donor.height,
        window.first,
        window.last,
        window.until_ms
    );
    Ok(())
}

/// Combine the signatures that authors returned into the installed record. An absent
/// author is reported and does not stop the assembly. A wrong or unknown file does.
/// Use the source that the authors reviewed: the record also keeps its contract set.
pub(super) fn assemble(
    local: &Local<'_>,
    window: Window,
    signatures: &Path,
    output: &Path,
) -> Result<()> {
    let mut expected: BTreeMap<_, _> = prepared(local, window)?
        .into_iter()
        .map(|request| (hex::encode(request.consent.original()), request))
        .collect();
    let dir = PrivateDirectory::open(signatures)?;
    let mut given: BTreeMap<String, [Option<Signature>; 2]> = BTreeMap::new();
    for name in dir.entries(SIGNATURES.len() * expected.len() + 1)? {
        let name = name.to_str().ok_or("invalid consent file name")?;
        let (id, kind) = name.split_once('.').ok_or("unknown consent file")?;
        let kind = SIGNATURES.iter().position(|suffix| *suffix == kind);
        let kind = kind.ok_or("unknown consent file")?;
        if !expected.contains_key(id) {
            return Err("unknown consent file".into());
        }
        let bytes = dir.read(name, ED25519_SIGNATURE)?;
        if bytes.len() != ED25519_SIGNATURE {
            return Err("expected a canonical Ed25519 consent".into());
        }
        given.entry(id.to_owned()).or_default()[kind] = Some(Signature::try_from_bytes(&bytes)?);
    }
    dir.revalidate()?;
    let mut signed = Vec::with_capacity(given.len());
    // A verifier outside this program needs the exact message of each manifest signature.
    let mut files = Vec::with_capacity(given.len() + 2);
    for (id, signatures) in given {
        let request = expected.remove(&id).ok_or("unknown consent file")?;
        let [Some(signature), Some(manifest_signature)] = signatures else {
            return Err(format!("the author must return both signatures for {id}").into());
        };
        files.push((format!("{id}.manifest.bin"), request.manifest));
        signed.push(Signed {
            consent: request.consent,
            signature,
            manifest_signature,
        });
    }
    signed.sort_by_key(|given| given.consent.original());
    let record = norito::encode_canonical(&signed)?;
    refuse(&void(local, &decode(&record)?))?;
    let set = norito::encode_canonical(&local.contracts.set())?;
    let mut files: Vec<_> = files
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    files.extend([(RECORD, record.as_slice()), (CONTRACT_SET, &set)]);
    publish(output, &files)?;
    for Prepared { consent, .. } in expected.values() {
        println!(
            "NO CONSENT original={} author={} executes_today={}: calls will be refused",
            hex::encode(consent.original()),
            consent.author,
            consent.program.executes
        );
    }
    println!(
        "consents={} absent={} reviewed_source={} record_sha256={} admitted=false",
        signed.len(),
        expected.len(),
        local.donor.height,
        hex::encode(sha(&record))
    );
    Ok(())
}

fn decode(record: &[u8]) -> Result<Vec<Signed>> {
    if record.is_empty() || record.len() > RECORD_LIMIT {
        return Err("invalid author consent record length".into());
    }
    let signed: Vec<Signed> = own_record(record)?;
    if !signed.is_sorted_by(|a, b| a.consent.original() < b.consent.original()) {
        return Err("noncanonical author consent record".into());
    }
    // The ledger can keep only one author signature for the manifest of one image.
    let mut manifests = BTreeMap::new();
    for given in &signed {
        let (target, signature) = (given.consent.replacement.target, &given.manifest_signature);
        if manifests
            .insert(target, signature)
            .is_some_and(|other| other != signature)
        {
            return Err("two manifest signatures for one image".into());
        }
    }
    Ok(signed)
}

/// Every reason why `given` is not the consent that this seat derives.
fn differences(own: &Prepared, given: &Signed) -> Vec<&'static str> {
    let Prepared {
        consent: own,
        manifest,
    } = own;
    let theirs = &given.consent;
    let mut reasons: Vec<_> = [
        (own.network != theirs.network, "another network"),
        (own.author != theirs.author, "another author"),
        (
            own.source != theirs.source || own.program != theirs.program,
            "another original program or manifest",
        ),
        (
            own.replacement != theirs.replacement,
            "another replacement image",
        ),
        (
            own.manifest_payload_sha256 != theirs.manifest_payload_sha256,
            "changed replacement manifest",
        ),
        (
            own.release_image_sha256 != theirs.release_image_sha256,
            "REBUILT RELEASE: another executable",
        ),
        (
            own.release_build_sha256 != theirs.release_build_sha256,
            "REBUILT RELEASE: another source manifest",
        ),
        (
            own.bindings != theirs.bindings,
            "contract owner, revision, code or address changed",
        ),
    ]
    .into_iter()
    .filter_map(|(differs, reason)| differs.then_some(reason))
    .collect();
    // The author's signature must cover the consent exactly as it was given.
    if !frame(theirs).is_ok_and(|bytes| given.signature.verify(&own.author, &bytes).is_ok()) {
        reasons.push("invalid signature");
    }
    if given
        .manifest_signature
        .verify(&own.author, manifest)
        .is_err()
    {
        reasons.push("invalid manifest signature");
    }
    let window = theirs.window;
    if Window::new(window.first, window.last, window.from_ms, window.until_ms).is_err() {
        reasons.push("unbounded window");
    }
    reasons
}

/// Explain each given consent that is void for this seat's source, images and release.
/// An empty result does not yet mean that the source lies inside the windows.
fn void(local: &Local<'_>, signed: &[Signed]) -> Vec<String> {
    let mut found = Vec::new();
    for given in signed {
        let theirs = &given.consent;
        let (original, window) = (theirs.original(), signed[0].consent.window);
        let mut reasons = match local.supplied.get(&original) {
            None => vec!["no supplied image for this original".to_owned()],
            Some(image) => match prepare(local, window, &original, image) {
                Ok(own) => differences(&own, given)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                Err(error) => vec![error.to_string()],
            },
        };
        if theirs.window != window {
            reasons.push("window differs between authors".to_owned());
        }
        if !reasons.is_empty() {
            found.push(format!(
                "VOID original={} author={} reason={}",
                hex::encode(original),
                theirs.author,
                reasons.join("; ")
            ));
        }
    }
    found
}

/// Reasons why no consent of this record can be used at this source.
fn outside(local: &Local<'_>, signed: &[Signed]) -> Vec<String> {
    let (height, time) = (local.donor.height, local.contracts.time_ms);
    let mut found = Vec::new();
    for window in signed.iter().map(|given| given.consent.window) {
        if !(window.first..=window.last).contains(&height) {
            found.push(format!(
                "OUTSIDE WINDOW source={height} heights={}..={}",
                window.first, window.last
            ));
        }
        if !(window.from_ms..=window.until_ms).contains(&time) {
            found.push(format!(
                "OUTSIDE WINDOW source_time_ms={time} times={}..={}",
                window.from_ms, window.until_ms
            ));
        }
    }
    found.dedup();
    found
}

/// Compare two contract sets program by program, then address by address.
fn contract_changes(before: &ContractSet, after: &ContractSet) -> Vec<String> {
    // Report each key once, in order, even when its value changed between the two sets.
    fn combined_keys<'a, K: Ord, V>(
        old: &'a BTreeMap<K, V>,
        new: &'a BTreeMap<K, V>,
    ) -> BTreeSet<&'a K> {
        old.keys().chain(new.keys()).collect()
    }

    let programs = |set: &ContractSet| -> Stored {
        let rows = set.stored.iter().cloned();
        rows.map(|row| (row.artifact, row.program)).collect()
    };
    let addresses = |set: &ContractSet| -> BTreeMap<String, BoundRow> {
        let rows = set.bound.iter().cloned();
        rows.map(|row| (row.binding.address.clone(), row)).collect()
    };
    let mut found = Vec::new();
    let (old, new) = (programs(before), programs(after));
    for artifact in combined_keys(&old, &new) {
        let change = match (old.get(artifact), new.get(artifact)) {
            (None, _) => "stored",
            (_, None) => "removed",
            (a, b) if a != b => "replaced",
            _ => continue,
        };
        found.push(format!(
            "PROGRAM CHANGED code={} change={change}",
            artifact.code_hash
        ));
    }
    let (old, new) = (addresses(before), addresses(after));
    for address in combined_keys(&old, &new) {
        let change = match (old.get(address), new.get(address)) {
            (None, Some(row)) => format!("added code={}", row.artifact.code_hash),
            (Some(_), None) => "removed".to_owned(),
            (Some(a), Some(b)) if a != b => format!(
                "updated revision={}->{} code={}->{}",
                a.binding.revision, b.binding.revision, a.artifact.code_hash, b.artifact.code_hash
            ),
            _ => continue,
        };
        found.push(format!(
            "CONTRACT CHANGED address={address} change={change}"
        ));
    }
    found
}

fn refuse(problems: &[String]) -> Result<()> {
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!("author consents refused\n{}", problems.join("\n")).into())
}

/// Report the state of collected consents at a later source. This admits nothing.
/// It names every void consent and every contract that changed since collection,
/// including contracts that no consent covers.
///
/// `rows` is the list of the rows without a use after the cut. The report counts those that no
/// rule can convert, for each contract. They void nothing, but a person must look at them before
/// operation 2. The complete list lies beside the report.
pub(super) fn review(
    local: &Local<'_>,
    consents: &Path,
    rows: &Result<List>,
    output: &Path,
) -> Result<()> {
    let dir = PrivateDirectory::open(consents)?;
    let signed = decode(&dir.read(RECORD, RECORD_LIMIT)?)?;
    let set = dir.read(CONTRACT_SET, CONTRACT_SET_LIMIT)?;
    let before: ContractSet = own_record(&set)?;
    dir.revalidate()?;
    let changes = contract_changes(&before, &local.contracts.set());
    let void = void(local, &signed);
    let outside = outside(local, &signed);
    // The first review comes before the requests go out, so that each author gets his rows with
    // his request. Nobody has signed then, and there is no window that the source could lie in.
    let inside = if signed.is_empty() {
        "no_consent".to_owned()
    } else {
        outside.is_empty().to_string()
    };
    let summary = format!(
        "consents={} void={} contract_changes={} inside_window={inside} source={} admitted=false",
        signed.len(),
        void.len(),
        changes.len(),
        local.donor.height
    );
    let mut problems = [void, changes, outside].concat();
    let mut unread = Vec::new();
    let mut files = Vec::new();
    match rows {
        Ok(rows) => {
            let named = rows.contracts().map(|line| format!("UNREAD ROWS {line}"));
            unread.extend(named);
            let (file, bytes) = rows.file();
            unread.push(format!(
                "contracts_with_unread_rows={} complete_list={file}",
                unread.len()
            ));
            files.push((file, bytes));
        }
        // Nobody may take a missing number for none.
        Err(error) => problems.push(format!("UNREAD ROWS are not known at this source: {error}")),
    }
    let lines = [
        std::slice::from_ref(&summary),
        problems.as_slice(),
        unread.as_slice(),
    ];
    let report = lines.concat().join("\n") + "\n";
    files.push(("consent-review.txt", report.as_bytes()));
    publish(output, &files)?;
    println!("{summary}");
    if let Some(numbers) = unread.last() {
        println!("{numbers}");
    }
    refuse(&problems)
}

/// Verify the installed consents at the cut, by original artifact. The contract rows come
/// from the authenticated source there. The second value names each consent that does not
/// count. An absent author is not an error.
pub(super) fn verified(
    local: &Local<'_>,
    record: &[u8],
) -> Result<(BTreeMap<ContractArtifactId, Verified>, Vec<String>)> {
    let signed = decode(record)?;
    let mut valid = BTreeMap::new();
    let mut ignored = Vec::new();
    for given in &signed {
        let one = std::slice::from_ref(given);
        let problems = [void(local, one), outside(local, one)].concat();
        if problems.is_empty() {
            let consent = &given.consent;
            let image = &local.supplied[&consent.original()];
            let mut manifest = image.manifest.clone();
            manifest.provenance = Some(ManifestProvenance {
                signer: consent.author.clone(),
                signature: given.manifest_signature.clone(),
            });
            valid.insert(
                consent.source,
                Verified {
                    replacement: consent.replacement.clone(),
                    code: image.code.clone(),
                    manifest,
                    consent_sha256: sha(&frame(consent)?),
                },
            );
        } else {
            ignored.extend(problems);
        }
    }
    Ok((valid, ignored))
}

#[cfg(test)]
#[path = "consent/tests.rs"]
pub(super) mod tests;
