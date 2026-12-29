//! The descriptor of one validator release, as the choices name it by its digest.
//!
//! The importer writes it from a reviewed package. The run and the seat signer only read it.
//! One build record from one signed commit names every program of the upgrade: the node, the
//! seat signer, the program that makes the first two new blocks, the program that converts the
//! State and prepares every request, and the program that makes the two transactions.

use iroha_data_model::{
    runtime::definition::{DefinitionId, SelectionId},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use sha2::{Digest, Sha256};

use super::{CutError, decode, refuse};

/// One validator release and the runtime rules that it was reviewed for.
#[derive(Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaValidatorReleaseV1")]
pub struct Release {
    /// The original network.
    pub network: [u8; 32],
    /// File name of the node program.
    pub validator: String,
    /// Its length in bytes.
    pub image_size: u64,
    /// SHA-256 of the node program.
    pub image_sha256: [u8; 32],
    /// SHA-256 of the manifest that the node program writes about itself.
    pub build_sha256: [u8; 32],
    /// The build record and the signed source that it names.
    pub source: SourceRecord,
    /// SHA-256 of the independent review list of the package.
    pub review_sha256: [u8; 32],
    /// Digest of the runtime support of this build.
    pub runtime_release: [u8; 32],
    /// Runtime selection after the change.
    pub selection: SelectionId,
    /// SHA-256 of the complete selection.
    pub selection_sha256: [u8; 32],
    /// SHA-256 of all published definitions.
    pub published_sha256: [u8; 32],
    /// Storage definition of the account controllers.
    pub controllers: DefinitionId,
    /// Digest of the keyed State schema.
    pub keyed_schema: [u8; 32],
    /// Whether the selection is the stock one.
    pub stock_selected: bool,
}

/// What the build record says about the source of one image. `prepare` writes the record
/// only after Git accepted the commit signature under the expected key. The record itself
/// carries no signature, so the validators sign its digest with the release.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSourceRecordV1")]
pub struct SourceRecord {
    /// SHA-256 of the complete build record.
    pub record_sha256: [u8; 32],
    /// The signed commit of every program.
    pub commit: String,
    /// Its Git tree.
    pub tree: String,
    /// Fingerprint of the key that signed the commit.
    pub signer: String,
    /// The complete feature list of the node build. It names no test-only part.
    pub features_sha256: [u8; 32],
    /// The program from the same build that opens a validator's key to sign a request.
    pub seat_signer_sha256: [u8; 32],
    /// The program from the same build that makes A+1 and A+2. It is not the node.
    pub cut_run_sha256: [u8; 32],
    /// The program from the same build that converts the State at A and prepares every request.
    /// One Cargo run makes it, the program above and the one below, so they have one feature
    /// list.
    pub verify_history_sha256: [u8; 32],
    /// The program from the same Cargo run that makes the two transactions of A+1 and A+2. It
    /// tells the owner of the account what the 32 bytes to sign stand for.
    pub cut_transactions_sha256: [u8; 32],
}

/// SHA-256 of the program that runs, not of a file that has replaced it since. A seat compares
/// it with the digest in the descriptor. This finds a mix-up. It proves nothing about a hostile
/// program, which can print any number: compare the file before its start too.
///
/// # Errors
/// The system does not name this program, or it cannot be read.
pub fn own_program() -> std::io::Result<[u8; 32]> {
    let path = if cfg!(target_os = "linux") {
        std::path::PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe()?
    };
    Ok(Sha256::digest(std::fs::read(path)?).into())
}

/// Whether `text` is a complete Git object ID that is not all zeros.
#[must_use]
pub fn object_id(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        && text.bytes().any(|c| c != b'0')
}

/// A full OpenPGP or SSH signing-key fingerprint, in the form that `prepare` accepts.
#[must_use]
pub fn fingerprint(text: &str) -> bool {
    match text.strip_prefix("SHA256:") {
        Some(key) => {
            key.len() == 43
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
        }
        None => {
            matches!(text.len(), 40 | 64)
                && text
                    .bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'A'..=b'F'))
        }
    }
}

impl Release {
    /// The first lines of the statement about the tests of this release. They name the commit,
    /// the node, the build record with all other programs, and the definitions.
    #[must_use]
    pub fn evidence_head(&self) -> String {
        format!(
            "taira-runtime-evidence:v1\ncommit {}\nimage {}\nrecord {}\ndefinitions {}\n",
            self.source.commit,
            hex::encode(self.image_sha256),
            hex::encode(self.source.record_sha256),
            hex::encode(self.published_sha256)
        )
    }

    /// Read a descriptor. Compare its SHA-256 with the signed choices first.
    ///
    /// # Errors
    /// Refuses noncanonical bytes, another network and a descriptor without its programs or
    /// its authenticated source.
    pub fn open(bytes: &[u8]) -> Result<Self, CutError> {
        let release: Self = decode(bytes)?;
        if release.network != TAIRA_NETWORK_ID_V1
            || [release.image_sha256, release.build_sha256].contains(&[0; 32])
        {
            return refuse("release descriptor names no Taira executable");
        }
        release.source.check()?;
        Ok(release)
    }
}

impl SourceRecord {
    /// Require the digest of every program and one authenticated source.
    ///
    /// # Errors
    /// Refuses a missing digest, commit, tree or signer.
    pub fn check(&self) -> Result<(), CutError> {
        if [
            self.record_sha256,
            self.features_sha256,
            self.seat_signer_sha256,
            self.cut_run_sha256,
            self.verify_history_sha256,
            self.cut_transactions_sha256,
        ]
        .contains(&[0; 32])
            || !object_id(&self.commit)
            || !object_id(&self.tree)
            || !fingerprint(&self.signer)
        {
            return refuse("release descriptor names no authenticated source");
        }
        Ok(())
    }
}
