//! Sign the finished snapshot at A+1 with this seat's snapshot key.
//!
//! Working choice, owner decision 25: the seat signer does this. A start accepts only a signed
//! snapshot. The run holds no key, and the node, which signs all other snapshots, cannot start
//! before this one exists.
//!
//! The folder is one generation of the seat's snapshot store, written by the run without a
//! signature. It is signed only if all of this holds:
//!
//! - this validator signed operation 4 itself, and the other three did too;
//! - the payload is the snapshot that operation 4 names, byte for byte;
//! - the small manifest beside it names this network, A+1, its hash and the payload's length;
//! - the folder holds these four files and nothing else, so also no signature yet;
//! - the digest to sign is the one that the run reported. The run computes it with the code of
//!   the node, so another layout of these files is refused here and not at the start.
//!
//! The file `snapshot.merkle.json` must be there, because the node reads it. The signature does
//! not cover it, so nothing is said about its contents. The digest of the policy for other
//! chains is shown, but no signed object names one. The node compares it with its own settings
//! at the start.
//!
//! The result is the file `snapshot.sig` in that folder. Nothing else is signed or written.
use std::{
    io::{Read as _, Write},
    path::Path,
};

use iroha_config_base::toml::TomlSource;
use iroha_crypto::{HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::migration::{TairaMigrationCertificateV1, TairaMigrationPlanV1},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_model_base::chain::ChainId;
use norito::codec::Encode as _;
use sha2::{Digest, Sha256};

use super::{
    NO_CONFIG, NO_FILE, OTHER_VALIDATOR, Result, USAGE, file, load, page, protect, sign, tell,
    validator,
};

/// Names, signing domain and manifest of `iroha_core::snapshot`, which keeps them private.
const PAYLOAD: &str = "snapshot.data";
pub(super) const MANIFEST: &str = "snapshot.fast.norito";
pub(super) const MERKLE: &str = "snapshot.merkle.json";
const DIGEST: &str = "snapshot.sha256";
const SIGNATURE: &str = "snapshot.sig";
const DOMAIN: &[u8] = b"iroha:snapshot-bundle:v1\0";
const VERSION: u8 = 1;
const MANIFEST_LIMIT: usize = 512;

const NO_STATEMENT: &str = "operation 4 is not signed by all four validators";
pub(super) const NO_FOLDER: &str = "cannot read the snapshot folder of this seat";
pub(super) const OTHER_FILES: &str =
    "the snapshot folder is already signed, incomplete or holds another file";
pub(super) const OTHER_PAYLOAD: &str = "the snapshot differs from the one in operation 4";
pub(super) const OTHER_MANIFEST: &str = "the manifest names another network, block or length";
pub(super) const OTHER_DIGEST: &str = "the digest to sign differs from the one of the run";
pub(super) const OTHER_KEY: &str = "the seat configuration names a separate snapshot key";

/// The part of the snapshot that a fast start reads first.
#[derive(
    Debug, PartialEq, Eq, norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::snapshot::EmergencyFastSnapshotManifestV1")]
pub(super) struct Manifest {
    pub(super) version: u8,
    pub(super) payload_len: u64,
    pub(super) chain_id: ChainId,
    pub(super) network_id: NetworkId,
    pub(super) committed_height: u64,
    pub(super) tip_hash: Option<HashOf<BlockHeader>>,
    pub(super) sccp_policy_hash: [u8; 32],
}

/// The statement of operation 4, if this validator signed it.
fn approved(
    statement: &[u8],
    certificate: &[u8],
    public: &PublicKey,
) -> Result<TairaMigrationPlanV1> {
    let plan = TairaMigrationPlanV1::from_signing_bytes(statement).map_err(|_| NO_STATEMENT)?;
    // The four keys come from the statement itself. It is trusted only because one of them is
    // this validator's own key: nobody else can make that signature.
    TairaMigrationCertificateV1::verify_bytes(certificate, &plan).map_err(|_| NO_STATEMENT)?;
    if !plan.committee().contains(public) {
        return Err(OTHER_VALIDATOR);
    }
    Ok(plan)
}

/// Digest and length of the payload. It can be larger than the memory that is worth locking.
fn payload(folder: &PrivateDirectory) -> Result<([u8; 32], u64)> {
    let retained = folder
        .open_retained_regular(PAYLOAD)
        .map_err(|_| NO_FOLDER)?;
    let mut file = retained.file();
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut length = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(|_| NO_FOLDER)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        length = u64::try_from(read)
            .ok()
            .and_then(|read| length.checked_add(read))
            .ok_or(NO_FOLDER)?;
    }
    retained.revalidate().map_err(|_| NO_FOLDER)?;
    Ok((digest.finalize().into(), length))
}

/// The 32 bytes that the node signs for one snapshot.
pub(super) fn signing_digest(payload: &[u8; 32], manifest: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    digest.update(payload);
    digest.update(Sha256::digest(manifest));
    digest.finalize().into()
}

/// Compare the complete folder with operation 4. Return the bytes to sign, the line that names
/// them and every value that they cover.
fn check(
    folder: &PrivateDirectory,
    name: &Path,
    plan: &TairaMigrationPlanV1,
    pin: &str,
) -> Result<([u8; 32], String, Vec<String>)> {
    let names = folder.entries(5).map_err(|_| OTHER_FILES)?;
    if names != [PAYLOAD, MANIFEST, MERKLE, DIGEST] {
        return Err(OTHER_FILES);
    }
    let (found, length) = payload(folder)?;
    let hex = hex::encode(found);
    let recorded = folder.read(DIGEST, 65).map_err(|_| NO_FOLDER)?;
    if found != plan.evidence().target_snapshot
        || recorded.as_slice() != format!("{hex}\n").as_bytes()
        || name.file_name().and_then(std::ffi::OsStr::to_str) != Some(hex.as_str())
    {
        return Err(OTHER_PAYLOAD);
    }
    let bytes = folder
        .read(MANIFEST, MANIFEST_LIMIT)
        .map_err(|_| NO_FOLDER)?;
    let manifest: Manifest = norito::codec::decode_adaptive(&bytes).map_err(|_| OTHER_MANIFEST)?;
    let boundary = plan.boundary();
    if manifest.encode() != bytes.as_slice()
        || manifest.version != VERSION
        || manifest.payload_len != length
        || manifest.chain_id.as_ref() != TAIRA_CHAIN_ID_V1
        || manifest.network_id != boundary.network
        || manifest
            .committed_height
            .checked_sub(boundary.last_archived)
            != Some(1)
        || manifest.tip_hash != Some(boundary.current_block)
    {
        return Err(OTHER_MANIFEST);
    }
    let digest = signing_digest(&found, &bytes);
    if hex::encode(digest) != pin {
        return Err(OTHER_DIGEST);
    }
    folder.revalidate().map_err(|_| NO_FOLDER)?;
    // Without `..`: a new field of the manifest does not compile before it is shown.
    let Manifest {
        version,
        payload_len,
        chain_id,
        network_id,
        committed_height,
        tip_hash,
        sccp_policy_hash,
    } = manifest;
    let tip = tip_hash.ok_or(OTHER_MANIFEST)?;
    let line = format!(
        "to sign: object=snapshot network={} first_new_block={committed_height} hash={} \
         payload={hex} digest={pin}",
        hex::encode(network_id.as_bytes()),
        hex::encode(tip.as_ref()),
    );
    let values = vec![
        format!("Manifest version    {version}"),
        format!("Chain               {chain_id}"),
        format!("Payload, bytes      {payload_len}"),
        format!("External policy     {}", hex::encode(sccp_policy_hash)),
    ];
    Ok((digest, line, values))
}

/// A node signs its snapshots with its identity key unless its file names another key. A
/// signature of the identity key would then be useless, so the file is refused.
fn identity_signs_snapshots(config: &Path, public: &PublicKey) -> Result<()> {
    let source = TomlSource::from_file(config).map_err(|_| NO_CONFIG)?;
    let Some(section) = source.table().get("snapshot") else {
        return Ok(());
    };
    let same = section.get("verification_public_key").is_none_or(|key| {
        key.as_str()
            .and_then(|key| key.parse::<PublicKey>().ok())
            .as_ref()
            == Some(public)
    });
    if same && section.get("signing_private_key").is_none() {
        Ok(())
    } else {
        Err(OTHER_KEY)
    }
}

/// One finished folder that this program has compared with operation 4.
pub(super) struct Reviewed {
    folder: PrivateDirectory,
    digest: [u8; 32],
    public: PublicKey,
    /// The line that names the snapshot, and below it every signed value.
    pub(super) text: String,
}

/// Read and check the folder without the key. `show` and the signature both use this.
pub(super) fn review(args: &[String]) -> Result<Reviewed> {
    let [folder, pin, statement, certificate, public] = args else {
        return Err(USAGE);
    };
    let public = validator(public)?;
    let plan = approved(
        &file(statement, "cannot read the statement of operation 4")?,
        &file(certificate, "cannot read the certificate of operation 4")?,
        &public,
    )?;
    let name = Path::new(folder);
    let folder = PrivateDirectory::open(name).map_err(|_| NO_FOLDER)?;
    let (digest, line, values) = check(&folder, name, &plan, pin)?;
    Ok(Reviewed {
        text: page(&line, &public, &values),
        folder,
        digest,
        public,
    })
}

pub(super) fn run(args: &[String], config: &Path, notice: &mut impl Write) -> Result<String> {
    let Reviewed {
        folder,
        digest,
        public,
        text,
    } = review(args)?;
    // Everything above is checked before the file with the key is opened.
    tell(notice, &text)?;
    protect()?;
    identity_signs_snapshots(config, &public)?;
    let signature = hex::encode(sign(&digest, &load(config, &public)?)?);
    folder
        .write_atomic(SIGNATURE, signature.as_bytes(), PublishMode::CreateNew)
        .map_err(|_| NO_FILE)?;
    Ok(format!(
        "signed purpose=snapshot validator={public} digest={} verified=true",
        hex::encode(digest)
    ))
}
