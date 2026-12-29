//! The two approvals beside the cut that a seat also signs: operation 1, the change of the
//! runtime, and the approval of a later release.
//!
//! Both types are here so that the seat signer can show every value in plain words. The node
//! engine owns operation 1 and keeps its types private. [`RuntimeRequest`] and
//! [`RuntimeCertificate`] repeat those layouts under the same type names, and the importer reads
//! each new request and each new certificate back with them before it writes the file. So a
//! difference between the two is found before anyone signs, and before anyone uses the result.
//!
//! [`RuntimeRequest`]: crate::taira_cut::requests::RuntimeRequest
//! [`RuntimeCertificate`]: crate::taira_cut::requests::RuntimeCertificate

use iroha_crypto::{PublicKey, Signature};
use iroha_data_model::{
    runtime::{definition::SelectionId, lifecycle::ChangeSetId},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

use super::{
    CutError, approved_by, check_committee, decode, encode, refuse,
    text::{field, row, validators},
};

/// Separates the approval of the runtime change from every other signature of a validator.
pub const RUNTIME_DOMAIN: &[u8] = b"iroha:taira:runtime-migration-authorization:v1\0";
/// Separates the approval of a later release from every other signature of a validator.
pub const SUCCESSOR_DOMAIN: &[u8] = b"iroha:taira:commission-successor-release:v1\0";

const REQUEST_LIMIT: usize = 1 << 16;
/// The limit of the node engine for the certificate of operation 1.
const CERTIFICATE_LIMIT: usize = 8192;
const FOREIGN: &str = "the request does not name the original Taira network";

fn read<T>(message: &[u8], domain: &[u8]) -> Result<T, CutError>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let frame = message
        .strip_prefix(domain)
        .filter(|frame| frame.len() <= REQUEST_LIMIT)
        .ok_or(CutError::Refused("the request has another purpose"))?;
    decode(frame)
}

/// Read a file with four signatures. The caller verifies them.
fn read_signed<T>(file: &[u8], limit: usize) -> Result<T, CutError>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    if file.is_empty() || file.len() > limit {
        return refuse("the signed approval is missing or too long");
    }
    decode(file)
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationScopeV1")]
struct RuntimeScope {
    genesis: [u8; 32],
    source_height: u64,
    source_block: [u8; 32],
    source_snapshot_sha256: [u8; 32],
    closed_journal_sha256: [u8; 32],
    first_height: u64,
    predecessor: [u8; 32],
    successor: [u8; 32],
    services: [u8; 32],
    draft_sha256: [u8; 32],
}

/// The message of operation 1, for reading only. The node engine makes and judges it.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationRequestV1")]
pub struct RuntimeRequest {
    scope: RuntimeScope,
    committee: [PublicKey; 4],
    runtime_release: [u8; 32],
    package_sha256: [u8; 32],
    qualification: [u8; 32],
}

impl RuntimeRequest {
    /// Read the exact message that the four validators sign.
    ///
    /// # Errors
    /// Refuses another domain, type or network, noncanonical bytes, four keys that are not a
    /// committee, and a change that does not begin directly after the last old block.
    pub fn from_signing_bytes(message: &[u8]) -> Result<Self, CutError> {
        let request: Self = read(message, RUNTIME_DOMAIN)?;
        request.check()?;
        Ok(request)
    }

    fn check(&self) -> Result<(), CutError> {
        check_committee(&self.committee)?;
        if self.scope.genesis != TAIRA_NETWORK_ID_V1 {
            return refuse(FOREIGN);
        }
        if self.scope.source_height.checked_add(1) != Some(self.scope.first_height) {
            return refuse("the new runtime does not begin directly after the last old block");
        }
        Ok(())
    }

    /// The four validators that must sign.
    #[must_use]
    pub const fn committee(&self) -> &[PublicKey; 4] {
        &self.committee
    }

    /// Every signed value in plain words. The seat signer prints exactly these lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Self {
            scope:
                RuntimeScope {
                    genesis,
                    source_height,
                    source_block,
                    source_snapshot_sha256,
                    closed_journal_sha256,
                    first_height,
                    predecessor,
                    successor,
                    services,
                    draft_sha256,
                },
            committee,
            runtime_release,
            package_sha256,
            qualification,
        } = self;
        let mut lines = vec![
            field("Last old block (A)", source_height),
            row("  hash", source_block),
            row("  old snapshot", source_snapshot_sha256),
            row("Network", genesis),
            row("Closed journal", closed_journal_sha256),
            field("New rules from", first_height),
            row("  present rules", predecessor),
            row("  new rules", successor),
            row("  services", services),
            row("  change draft", draft_sha256),
            row("Runtime release", runtime_release),
            row("Release descriptor", package_sha256),
            row("Test evidence", qualification),
        ];
        lines.extend(validators(committee));
        lines
    }
}

/// Operation 1 with its four signatures, the file `runtime-certificate.norito`.
///
/// For reading only, like [`RuntimeRequest`]: this checks the signatures and the rules of the
/// request. Only the node engine compares the request with the one approved change.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationCertificateV1")]
pub struct RuntimeCertificate {
    request: RuntimeRequest,
    signatures: [Signature; 4],
}

impl RuntimeCertificate {
    /// Join the four signatures to the request that they cover.
    ///
    /// # Errors
    /// Refuses a request that breaks a rule, and a missing, foreign or misplaced signature.
    pub fn assemble(request: RuntimeRequest, signatures: [Signature; 4]) -> Result<Self, CutError> {
        let certificate = Self {
            request,
            signatures,
        };
        certificate.verify()?;
        Ok(certificate)
    }

    /// Read and verify the file.
    ///
    /// # Errors
    /// Refuses another type, noncanonical bytes, broken rules and invalid signatures.
    pub fn open(file: &[u8]) -> Result<Self, CutError> {
        let certificate: Self = read_signed(file, CERTIFICATE_LIMIT)?;
        certificate.verify()?;
        Ok(certificate)
    }

    fn verify(&self) -> Result<(), CutError> {
        self.request.check()?;
        let message = norito::encode_canonical_with_prefix(&self.request, RUNTIME_DOMAIN)
            .map_err(|_| CutError::Refused("the object cannot be encoded"))?;
        approved_by(&self.request.committee, &message, &self.signatures)
    }

    /// The exact bytes of the file.
    ///
    /// # Errors
    /// Fails only when the encoder fails.
    pub fn to_bytes(&self) -> Result<Vec<u8>, CutError> {
        encode(self)
    }

    /// What the four signed.
    #[must_use]
    pub const fn request(&self) -> &RuntimeRequest {
        &self.request
    }
}

/// The on-chain change that takes the network from the present rules to the new ones.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaSuccessorChangeV1")]
pub struct SuccessorChange {
    /// Identity of the change set.
    pub id: ChangeSetId,
    /// SHA-256 of the exact change set.
    pub sha256: [u8; 32],
    /// Block at which the change takes effect.
    pub effective_height: u64,
}

/// The approval of a release after the first one.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSuccessorReleaseReviewV1")]
pub struct SuccessorRelease {
    /// The original network.
    pub network: [u8; 32],
    /// The four validators of the running release, in the order of their signatures.
    pub committee: [PublicKey; 4],
    /// SHA-256 of the complete approval of the running release.
    pub predecessor_approval: [u8; 32],
    /// SHA-256 of the descriptor of the running release.
    pub predecessor_release: [u8; 32],
    /// SHA-256 of the descriptor of the new release.
    pub release: [u8; 32],
    /// The rules that are active while the new release starts.
    pub active: SelectionId,
    /// The on-chain change that new rules need.
    pub change: Option<SuccessorChange>,
    /// No change may take effect at or before this height.
    pub after: u64,
}

impl SuccessorRelease {
    /// Check the rules that need no other file.
    ///
    /// # Errors
    /// Refuses another network, four keys that are not a committee, the running release itself
    /// and a change that takes effect too early.
    pub fn check(&self) -> Result<(), CutError> {
        check_committee(&self.committee)?;
        if self.network != TAIRA_NETWORK_ID_V1 {
            return refuse(FOREIGN);
        }
        if self.release == self.predecessor_release {
            return refuse("the running release is already approved");
        }
        if let Some(change) = &self.change
            && change.effective_height <= self.after
        {
            return refuse("the on-chain change takes effect too early");
        }
        Ok(())
    }

    /// The exact message that each of the four validators signs.
    ///
    /// # Errors
    /// Refuses a review that breaks a rule of [`Self::check`].
    pub fn signing_bytes(&self) -> Result<Vec<u8>, CutError> {
        self.check()?;
        norito::encode_canonical_with_prefix(self, SUCCESSOR_DOMAIN)
            .map_err(|_| CutError::Refused("the object cannot be encoded"))
    }

    /// Read back a message that [`Self::signing_bytes`] wrote, for the program that signs it.
    ///
    /// # Errors
    /// Refuses another domain or type, noncanonical bytes and broken rules.
    pub fn from_signing_bytes(message: &[u8]) -> Result<Self, CutError> {
        let review: Self = read(message, SUCCESSOR_DOMAIN)?;
        review.check()?;
        Ok(review)
    }

    /// Verify the four signatures over this review.
    ///
    /// # Errors
    /// Refuses broken rules and a missing, foreign or misplaced signature.
    pub fn verify(&self, signatures: &[Signature; 4]) -> Result<(), CutError> {
        approved_by(&self.committee, &self.signing_bytes()?, signatures)
    }

    /// Every signed value in plain words. The seat signer prints exactly these lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Self {
            network,
            committee,
            predecessor_approval,
            predecessor_release,
            release,
            active,
            change,
            after,
        } = self;
        let mut lines = vec![
            row("New release", release),
            row("Running release", predecessor_release),
            row("  its approval", predecessor_approval),
            row("Network", network),
            row("Present rules", &active.0),
            field("No change up to", after),
        ];
        match change {
            None => lines.push("On-chain change: none, the rules stay as they are".to_owned()),
            Some(SuccessorChange {
                id,
                sha256,
                effective_height,
            }) => lines.extend([
                field("On-chain change at", effective_height),
                row("  identity", &id.0),
                row("  SHA-256", sha256),
            ]),
        }
        lines.extend(validators(committee));
        lines
    }
}

/// A later release with its four signatures, the file `successor-authorization.norito`.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSuccessorAuthorizationV1")]
pub struct SuccessorApproval {
    review: SuccessorRelease,
    signatures: [Signature; 4],
}

impl SuccessorApproval {
    /// Join the four signatures to the review that they cover.
    ///
    /// # Errors
    /// Refuses a review that breaks a rule, and a missing, foreign or misplaced signature.
    pub fn assemble(
        review: SuccessorRelease,
        signatures: [Signature; 4],
    ) -> Result<Self, CutError> {
        review.verify(&signatures)?;
        Ok(Self { review, signatures })
    }

    /// Read and verify the file. The keys come from the file itself, so the caller selects it by
    /// its digest.
    ///
    /// # Errors
    /// Refuses another type, noncanonical bytes, broken rules and invalid signatures.
    pub fn open(file: &[u8]) -> Result<Self, CutError> {
        let approval: Self = read_signed(file, REQUEST_LIMIT)?;
        approval.review.verify(&approval.signatures)?;
        Ok(approval)
    }

    /// The exact bytes of the file.
    ///
    /// # Errors
    /// Fails only when the encoder fails.
    pub fn to_bytes(&self) -> Result<Vec<u8>, CutError> {
        encode(self)
    }

    /// What the four signed.
    #[must_use]
    pub const fn review(&self) -> &SuccessorRelease {
        &self.review
    }
}

#[cfg(test)]
mod tests;
