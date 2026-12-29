//! Proposed, single-use Taira runtime migration authorization.
//!
//! This is a read-only verifier. No instruction can install this receipt. The offline
//! conversion of the predecessor's last State installs it, together with the runtime that it
//! approves, before the first block of this release exists. That State, at the source height,
//! is the first one that may carry it. Ratification, conversion and certification of both
//! successors remain separate. The certificate neither schedules a change nor attests support
//! for one.
//!
//! The release fixes the original network, runtime, committee, closed journal and the
//! reviewed content of the change. The final predecessor cut is not known when a release
//! is built, so its height, block and snapshot are signed by all four pinned validators.
//! [`verify_restored`] compares those signed values with the commissioned archive and
//! with the durable block of the same Kura. A receipt alone never selects a cut. That
//! comparison needs the certified successor, so a node still cannot start from the source
//! height. Only the offline run that makes the first block opens that State.

#[path = "taira_migration/repair.rs"]
mod repair;

use std::collections::BTreeMap;

use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    runtime::{
        TRIGGER_LIFECYCLE_SERVICE_CLOSURE,
        definition::{DefinitionDescriptorV1, DefinitionId, SelectionId},
        lifecycle::{
            ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RootScopeV1,
            SelectionTransitionV1, committee_digest,
        },
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::state_path::StatePath;
use mv::storage::StorageReadOnly;
use sha2::{Digest, Sha256};

use crate::{kura::Kura, state::WorldReadOnly};

/// Native, unscoped path reserved for the separately commissioned receipt.
pub const CERTIFICATE_PATH: &str = "runtime/taira_migration/certificate";

const DOMAIN: &[u8] = b"iroha:taira:runtime-migration-authorization:v1\0";
// The closed journal below was reviewed at this height. No earlier cut contains it.
const EARLIEST: u64 = 22_483;
const LIMIT: usize = 8192;
const HISTORY_LIMIT: usize = 4 << 20;

// Public commitments from the original finality archive and its signed donor.
// The journal is the exact five-row, empty-undo conversion, not the digest of
// the original donor's different encoding or a support record for the new host.
const JOURNAL: &str = "65d2930af8e6af76e3bc32901235a553f0ec0d9536b3668dc0377b34898bc112";
const PREDECESSOR: &str = "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b";
// Two interfaces close their admissions at the effective height, so a successor identity
// depends on it. Nothing else in the change does. Pin the complete reviewed change once,
// at this reference height. A change for any other cut must reproduce it exactly after
// restoring these two fields.
const REFERENCE_HEIGHT: u64 = 22_484;
const REFERENCE_SUCCESSOR: &str =
    "359e88c525de2ace63fe416d19c878128f9f519f6c3cf169082939eaabfaee3d";
const REFERENCE_DRAFT: &str = "80d6dfb7a0c04acd119c03a731f4be885d536e662954e9a5ea41666efd2f61ba";
const SERVICES: &str = "e76d154c39845f2fca23f8c7f9b60f1f5518527881fb2ce33669d6ffce037aa1";
const COMMITTEE: &str = "39efec28b12f80dcea51c060e268c834375258fe5dc1c404c8c4b0aa4a840327";
// committee_digest is order-insensitive. Also pin SHA-256 of the canonical
// Vec<PublicKey> in the finalizing order authenticated at A and A+1.
const ORDER: &str = "b9484dc6454b49a96a3b2363d9ce0c3ab09df0f8f5709dc3bc25c619f21de72a";

const ORIGINAL_SERVICES: &str = "233cb26adc22d4624ce7426c8f315884834b86c66de74a9ba91f5a7b31442fcb";
const ORIGINAL_CHANGE: &str = "39dca694f521d14e4ddfd2ce278a7356c84ffee7da72493a79999dae23f8f91f";
const ORIGINAL_HEIGHT: u64 = 12_794;
const REPAIRED: &str = "f4f73c1261d087963bdfdd045b09551e9dbefbc889b9e735b62f72d9e49e07bb";
const REPAIR_PARENT: &str = "56c2328657d63a48e18c7d1bac5ae8f2406e6e71249a630ece7b504d0f9cd491";

fn pin(text: &str) -> [u8; 32] {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).expect("fixed public Taira commitment");
    bytes
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationScopeV1")]
struct Scope {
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

/// Final predecessor block and the signed State snapshot taken after it.
/// Each validator supplies these values from its own authenticated archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceCut {
    /// Height of the last predecessor block.
    pub height: u64,
    /// Iroha header hash of that block.
    pub block: [u8; 32],
    /// SHA-256 of the complete predecessor snapshot payload at that height.
    pub snapshot_sha256: [u8; 32],
}

impl Scope {
    fn new(cut: SourceCut, successor: [u8; 32], draft_sha256: [u8; 32]) -> Result<Self, String> {
        let scope = Self {
            genesis: TAIRA_NETWORK_ID_V1,
            source_height: cut.height,
            source_block: cut.block,
            source_snapshot_sha256: cut.snapshot_sha256,
            closed_journal_sha256: pin(JOURNAL),
            first_height: cut.height.checked_add(1).ok_or("Taira cut overflow")?,
            predecessor: pin(PREDECESSOR),
            successor,
            services: pin(SERVICES),
            draft_sha256,
        };
        scope.check()?;
        Ok(scope)
    }

    fn check(&self) -> Result<(), String> {
        let reference = self.first_height == REFERENCE_HEIGHT;
        if self.genesis != TAIRA_NETWORK_ID_V1
            || self.closed_journal_sha256 != pin(JOURNAL)
            || self.predecessor != pin(PREDECESSOR)
            || self.services != pin(SERVICES)
            || self.source_height < EARLIEST
            || self.source_height.checked_add(1) != Some(self.first_height)
            || [
                self.source_block,
                self.source_snapshot_sha256,
                self.successor,
                self.draft_sha256,
            ]
            .contains(&[0; 32])
            || self.source_block == TAIRA_NETWORK_ID_V1
            || self.successor == self.predecessor
            || reference != (self.successor == pin(REFERENCE_SUCCESSOR))
            || reference != (self.draft_sha256 == pin(REFERENCE_DRAFT))
        {
            return Err("unreviewed Taira migration scope".into());
        }
        Ok(())
    }

    fn cut(&self) -> SourceCut {
        SourceCut {
            height: self.source_height,
            block: self.source_block,
            snapshot_sha256: self.source_snapshot_sha256,
        }
    }

    /// Whether a World of `network` after block `height` may carry this receipt. The conversion
    /// installs the receipt and the runtime at the source height itself, so that a State under
    /// the predecessor's runtime never has to execute the first block of this release.
    fn admits(&self, network: NetworkId, height: u64) -> bool {
        network.as_bytes() == &TAIRA_NETWORK_ID_V1 && height >= self.source_height
    }

    /// Refuse a receipt that was signed for another predecessor cut.
    #[cfg(any(test, feature = "taira-cut"))]
    fn names(&self, cut: &SourceCut) -> Result<(), String> {
        if self.cut() != *cut {
            return Err("Taira runtime migration receipt names another predecessor cut".into());
        }
        Ok(())
    }

    /// Refuse a World that runs another runtime than the approved one.
    #[cfg(any(test, feature = "taira-cut"))]
    fn selects(&self, selected: SelectionId) -> Result<(), String> {
        if selected.0 != self.successor {
            return Err("Taira runtime migration receipt approves another runtime".into());
        }
        Ok(())
    }
}

fn draft_digest(draft: &ChangeSetV1) -> Result<[u8; 32], String> {
    norito::encode_canonical(draft)
        .map(|bytes| Sha256::digest(bytes).into())
        .map_err(|error| error.to_string())
}

// The digest of the same change at the reviewed reference height.
fn reference_digest(draft: &ChangeSetV1) -> Result<[u8; 32], String> {
    let mut reference = draft.clone();
    reference.effective_height = REFERENCE_HEIGHT;
    reference.successor = SelectionId(pin(REFERENCE_SUCCESSOR));
    draft_digest(&reference)
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationRequestV1")]
struct Statement {
    scope: Scope,
    committee: [PublicKey; 4],
    runtime_release: [u8; 32],
    package_sha256: [u8; 32],
    qualification: [u8; 32],
}

impl Statement {
    fn check(&self) -> Result<(), String> {
        let order =
            norito::encode_canonical(&self.committee.to_vec()).map_err(|e| e.to_string())?;
        self.scope.check()?;
        if [
            self.runtime_release,
            self.package_sha256,
            self.qualification,
        ]
        .contains(&[0; 32])
            || self
                .committee
                .iter()
                .any(|k| k.try_algorithm().ok() != Some(Algorithm::BlsNormal))
            || committee_digest(&self.committee).map_err(|e| e.to_string())? != pin(COMMITTEE)
            || <[u8; 32]>::from(Sha256::digest(order)) != pin(ORDER)
        {
            return Err("unreviewed Taira migration roster or evidence".into());
        }
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        norito::encode_canonical_with_prefix(self, DOMAIN).map_err(|e| e.to_string())
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationCertificateV1")]
struct Certificate {
    statement: Statement,
    signatures: [Signature; 4],
}

impl Certificate {
    fn signatures(&self) -> Result<(), String> {
        let payload = self.statement.bytes()?;
        for (key, signature) in self.statement.committee.iter().zip(&self.signatures) {
            signature
                .verify(key, &payload)
                .map_err(|_| "invalid or misplaced Taira runtime migration signature")?;
        }
        Ok(())
    }

    fn read(bytes: &[u8]) -> Result<Self, String> {
        let receipt = Self::before_signatures(bytes)?;
        receipt.signatures()?;
        Ok(receipt)
    }

    /// Every check of [`Self::read`] that comes before the four signatures.
    fn before_signatures(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > LIMIT {
            return Err("invalid Taira runtime migration receipt length".into());
        }
        let receipt: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|e| e.to_string())?;
        if norito::encode_canonical(&receipt).map_err(|e| e.to_string())? != bytes {
            return Err("noncanonical Taira runtime migration receipt".into());
        }
        receipt.statement.check()?;
        Ok(receipt)
    }
}

/// One unsigned, independently reproducible request. Preparing it neither
/// qualifies the release nor grants authority to use it.
pub struct Request(Statement);

impl Request {
    /// Bind the exact reviewed, still-unqualified change to this validator's own
    /// authenticated cut, separately reviewed qualification evidence, the runtime
    /// release and the complete release package.
    ///
    /// # Errors
    /// Refuses any other change, a change that does not begin right after the cut,
    /// another committee or signing order, and absent evidence.
    pub fn for_cut(
        draft: &ChangeSetV1,
        committee: &[PublicKey],
        cut: SourceCut,
        runtime_release: [u8; 32],
        package_sha256: [u8; 32],
        qualification: [u8; 32],
    ) -> Result<Self, String> {
        let mut profiles = draft.transitions.iter().filter_map(|step| match step {
            SelectionTransitionV1::SetServicesProfile(id) => Some(id.0),
            _ => None,
        });
        if draft.network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || draft.root != RootScopeV1::Universal
            || cut.height.checked_add(1) != Some(draft.effective_height)
            || draft.qualification != [0; 32]
            || draft.predecessor.0 != pin(PREDECESSOR)
            || draft.publish.len() != 7
            || profiles.next() != Some(pin(SERVICES))
            || profiles.next().is_some()
            || reference_digest(draft)? != pin(REFERENCE_DRAFT)
        {
            return Err("unreviewed Taira runtime migration draft".into());
        }
        let roster: &[PublicKey; 4] = committee
            .try_into()
            .map_err(|_| "expected four Taira seats")?;
        let statement = Statement {
            scope: Scope::new(cut, draft.successor.0, draft_digest(draft)?)?,
            committee: (*roster).clone(),
            runtime_release,
            package_sha256,
            qualification,
        };
        statement.check()?;
        Ok(Self(statement))
    }

    /// The predecessor cut named by the signed statement.
    #[must_use]
    pub fn source(&self) -> SourceCut {
        self.0.scope.cut()
    }

    /// Canonical, domain-separated bytes for independent approval by every seat.
    ///
    /// # Errors
    /// Fails if the canonical signing message cannot be encoded.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, String> {
        self.0.bytes()
    }

    /// Assemble four detached approvals in the original finalizing order.
    ///
    /// # Errors
    /// Rejects an invalid approval or any change on canonical readback.
    pub fn assemble(&self, signatures: [Signature; 4]) -> Result<Vec<u8>, String> {
        let certificate = Certificate {
            statement: self.0.clone(),
            signatures,
        };
        let bytes = norito::encode_canonical(&certificate).map_err(|e| e.to_string())?;
        self.verify_stored(&bytes)?;
        Ok(bytes)
    }

    /// Verify the complete stored receipt against this independently prepared request.
    ///
    /// # Errors
    /// Rejects malformed, unsigned, foreign or differently qualified receipts.
    pub fn verify_stored(&self, bytes: &[u8]) -> Result<(), String> {
        if Certificate::read(bytes)?.statement != self.0 {
            return Err("Taira migration receipt differs from reviewed request".into());
        }
        Ok(())
    }

    /// The bytes of a receipt for this request that nobody signed. A fixed text stands in the
    /// place of the four signatures, so every ordinary reader refuses it.
    ///
    /// A rehearsal of the conversion needs a receipt before the four validators approve one.
    ///
    /// # Errors
    /// Fails if the receipt cannot be encoded.
    ///
    /// TODO: delete with the feature `taira-cut` after the adoption.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn unsigned_receipt_for_tests(&self) -> Result<Vec<u8>, String> {
        let nobody = Signature::from_bytes(b"test: no validator signed this receipt");
        norito::encode_canonical(&Certificate {
            statement: self.0.clone(),
            signatures: std::array::from_fn(|_| nobody.clone()),
        })
        .map_err(|error| error.to_string())
    }
}

// Project only the closed prefix. A later ordinary approval must neither
// invalidate the original receipt nor become part of what its signers approved.
#[derive(norito::derive::JsonSerialize)]
struct Journal {
    revert: BTreeMap<[u8; 32], Option<ChangeSetRecordV1>>,
    blocks: BTreeMap<[u8; 32], ChangeSetRecordV1>,
}

fn closed_journal<'a>(
    rows: impl Iterator<Item = (&'a ChangeSetId, &'a ChangeSetRecordV1)>,
    statement: &Statement,
) -> Result<(), String> {
    let scope = &statement.scope;
    let mut journal = Journal {
        revert: BTreeMap::new(),
        blocks: BTreeMap::new(),
    };
    for (id, row) in rows {
        let change = &row.change_set;
        if let ChangeSetStatusV1::Activated(at) = row.status
            && (at == scope.first_height
                || change.successor.0 == scope.successor
                || change.predecessor.0 == scope.predecessor)
        {
            return Err("conflicting Taira migration provenance".into());
        }
        if row.approved_height > scope.source_height {
            if matches!(row.status, ChangeSetStatusV1::Activated(at) if at <= scope.source_height) {
                return Err("backdated Taira runtime decision".into());
            }
            continue;
        }
        if journal.blocks.len() == 5
            || !matches!(row.status, ChangeSetStatusV1::Activated(at) if at <= scope.source_height)
            || change.qualification == statement.qualification
            || !row.attestations.is_empty()
            || journal.blocks.insert(id.0, row.clone()).is_some()
        {
            return Err("unexpected Taira runtime history".into());
        }
    }
    let text = norito::json::to_json_bounded(&journal, HISTORY_LIMIT).map_err(|e| e.to_string())?;
    if journal.blocks.len() != 5
        || <[u8; 32]>::from(Sha256::digest(text.as_bytes())) != pin(JOURNAL)
    {
        return Err("Taira closed activation journal changed".into());
    }
    Ok(())
}

pub(super) struct Retained {
    pub(super) successor: SelectionId,
    pub(super) predecessor: SelectionId,
    pub(super) repaired: SelectionId,
    pub(super) foundation: SelectionId,
}

impl Retained {
    // The original signed service descriptor predates the current catalog.
    // Its exact publication, identity and trigger closure are verified below.
    pub(super) fn original_trigger(
        &self,
        change: ChangeSetId,
        height: u64,
        profile: DefinitionId,
    ) -> bool {
        change.0 == pin(ORIGINAL_CHANGE)
            && height == ORIGINAL_HEIGHT
            && profile.0 == pin(ORIGINAL_SERVICES)
    }
}

fn check_profiles(
    world: &impl WorldReadOnly,
    catalog: &super::ReleaseCatalog,
) -> Result<(), String> {
    let closure: [u8; 32] = iroha_crypto::Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into();
    let current = DefinitionId(pin(SERVICES));
    if !catalog
        .service_enabled(current, "trigger_lifecycle", closure)
        .map_err(|e| e.to_string())?
        || world.runtime_definitions().get(&current) != catalog.definitions.get(&current)
    {
        return Err("unsupported Taira migration services".into());
    }
    let old = DefinitionId(pin(ORIGINAL_SERVICES));
    let original = world
        .runtime_change_sets()
        .get(&ChangeSetId(pin(ORIGINAL_CHANGE)))
        .ok_or("missing original trigger activation")?;
    let descriptor = world
        .runtime_definitions()
        .get(&old)
        .ok_or("missing original trigger profile")?;
    let DefinitionDescriptorV1::ServicesProfile(profile) = descriptor else {
        return Err("invalid original Taira service publication".into());
    };
    if descriptor.id().map_err(|e| e.to_string())? != old
        || !original.change_set.publish.contains(descriptor)
        || !profile.services.is_sorted_by(|a, b| a.name < b.name)
        || !profile
            .services
            .iter()
            .any(|s| s.name == "trigger_lifecycle" && s.reference_closure == closure)
    {
        return Err("Taira migration would alter the original trigger closure".into());
    }
    Ok(())
}

fn stored(world: &impl WorldReadOnly) -> Result<Option<Certificate>, String> {
    stored_by(world, Certificate::read)
}

fn stored_by(
    world: &impl WorldReadOnly,
    read: fn(&[u8]) -> Result<Certificate, String>,
) -> Result<Option<Certificate>, String> {
    let path: StatePath = CERTIFICATE_PATH
        .parse()
        .expect("fixed Taira migration path");
    world
        .smart_contract_state()
        .get(&path)
        .map(|raw| read(raw))
        .transpose()
}

/// Match the signed predecessor cut of a restored World with the archive
/// commissioned on the same Kura. Call this after the certified walk and before
/// publishing the State. Signatures alone do not prove which chain was read.
/// A World without a receipt is accepted here. If its selected runtime is the
/// migrated one, the activation lineage check refuses it.
///
/// # Errors
/// Refuses a receipt without its archive, and any difference in height, durable
/// block or source snapshot.
pub(crate) fn verify_restored(world: &impl WorldReadOnly, kura: &Kura) -> Result<(), String> {
    let Some(receipt) = stored(world)? else {
        return Ok(());
    };
    if kura.taira_encoding_boundary().is_none() {
        return Err("Taira runtime migration receipt without its original archive".into());
    }
    kura.verify_taira_runtime_source(&receipt.statement.scope.cut())
}

/// Match the receipt of a converted World with the cut that the caller authenticated itself.
///
/// The offline run opens the converted State at the source height, where no certified successor
/// and no commissioned archive exist yet, so [`verify_restored`] cannot answer there. The caller
/// must have read `cut` from the original archive and from the predecessor's own snapshot.
/// Unlike a restored World, a converted World without a receipt is refused.
///
/// # Errors
/// Refuses an absent or invalid receipt, one that was signed for another cut, and a World that
/// has not selected the approved runtime.
#[cfg(any(test, feature = "taira-cut"))]
pub(crate) fn verify_source(world: &impl WorldReadOnly, cut: &SourceCut) -> Result<(), String> {
    names_source(stored(world)?, world, cut)
}

/// [`verify_source`] for a World whose receipt nobody signed. Everything except the four
/// signatures is checked by the same code.
///
/// # Errors
/// Refuses everything that [`verify_source`] refuses, except for missing signatures.
///
/// TODO: delete with the feature `taira-cut` after the adoption.
#[cfg(any(test, all(feature = "taira-cut", feature = "iroha-core-tests")))]
pub(crate) fn verify_source_with_unsigned_receipt_for_tests(
    world: &impl WorldReadOnly,
    cut: &SourceCut,
) -> Result<(), String> {
    names_source(
        stored_by(world, Certificate::before_signatures)?,
        world,
        cut,
    )
}

/// The checks of [`verify_source`] after the receipt was read.
#[cfg(any(test, feature = "taira-cut"))]
fn names_source(
    receipt: Option<Certificate>,
    world: &impl WorldReadOnly,
    cut: &SourceCut,
) -> Result<(), String> {
    let receipt = receipt.ok_or("the converted State has no Taira runtime migration receipt")?;
    let scope = &receipt.statement.scope;
    scope.names(cut)?;
    scope.selects(world.runtime_selection().id().map_err(|e| e.to_string())?)
}

/// Only inspect an already authenticated World. [`verify_restored`] separately
/// matches its signed source with the archive when a State is restored.
pub(super) fn read(
    world: &impl WorldReadOnly,
    network: NetworkId,
    height: u64,
    catalog: &super::ReleaseCatalog,
) -> Result<Option<Retained>, String> {
    stored(world)?
        .map(|receipt| explain(&receipt.statement, world, network, height, catalog))
        .transpose()
}

/// [`read`] for a World whose receipt nobody signed. Everything except the four signatures is
/// checked by the same code.
///
/// TODO: delete with the feature `taira-cut` after the adoption.
#[cfg(any(test, all(feature = "taira-cut", feature = "iroha-core-tests")))]
pub(super) fn read_with_unsigned_receipt_for_tests(
    world: &impl WorldReadOnly,
    network: NetworkId,
    height: u64,
    catalog: &super::ReleaseCatalog,
) -> Result<Option<Retained>, String> {
    stored_by(world, Certificate::before_signatures)?
        .map(|receipt| explain(&receipt.statement, world, network, height, catalog))
        .transpose()
}

/// Every check of [`read`] after the four signatures, which no test can make.
fn explain(
    statement: &Statement,
    world: &impl WorldReadOnly,
    network: NetworkId,
    height: u64,
    catalog: &super::ReleaseCatalog,
) -> Result<Retained, String> {
    if !statement.scope.admits(network, height) {
        return Err("foreign or premature Taira runtime migration receipt".into());
    }
    closed_journal(world.runtime_change_sets().iter(), statement)?;
    check_profiles(world, catalog)?;
    let raw_repair = world
        .smart_contract_state()
        .get("sorafs/repair/certificate")
        .ok_or("missing preceding Taira repair certificate")?;
    repair::verify(raw_repair, &statement.committee)?;
    Ok(Retained {
        successor: SelectionId(statement.scope.successor),
        predecessor: SelectionId(statement.scope.predecessor),
        repaired: SelectionId(pin(REPAIRED)),
        foundation: SelectionId(pin(REPAIR_PARENT)),
    })
}

#[cfg(test)]
#[path = "taira_migration/tests.rs"]
pub(crate) mod tests;
