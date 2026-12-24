//! Proposed, single-use Taira runtime migration authorization.
//!
//! This is a read-only verifier. No instruction can install this receipt.
//! Ratification, installation, validation of the actual source block and
//! snapshot against Kura, and certification of both successors remain separate.
//! The certificate neither schedules a change nor attests support for one.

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

use crate::state::WorldReadOnly;

/// Native, unscoped path reserved for the separately commissioned receipt.
pub const CERTIFICATE_PATH: &str = "runtime/taira_migration/certificate";

const DOMAIN: &[u8] = b"iroha:taira:runtime-migration-authorization:v1\0";
const LAST: u64 = 22_483;
const FIRST: u64 = LAST + 1;
const LIMIT: usize = 8192;
const HISTORY_LIMIT: usize = 4 << 20;

// Public commitments from the original finality archive and its signed donor.
// The journal is the exact five-row, empty-undo conversion, not the digest of
// the original donor's different encoding or a support record for the new host.
const SOURCE: &str = "9cd4b5d8542d334a7e90e5db565ad9fa09397f457fbd4dfd60d3b29113dcccbb";
const SNAPSHOT: &str = "a89a9c8e4c06f67320e0383ff6514eb04c13f3f398c524d8fa57590fcf16e1b2";
const JOURNAL: &str = "65d2930af8e6af76e3bc32901235a553f0ec0d9536b3668dc0377b34898bc112";
const DRAFT: &str = "80d6dfb7a0c04acd119c03a731f4be885d536e662954e9a5ea41666efd2f61ba";
const PREDECESSOR: &str = "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b";
const SUCCESSOR: &str = "359e88c525de2ace63fe416d19c878128f9f519f6c3cf169082939eaabfaee3d";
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

fn scope() -> Scope {
    Scope {
        genesis: TAIRA_NETWORK_ID_V1,
        source_height: LAST,
        source_block: pin(SOURCE),
        source_snapshot_sha256: pin(SNAPSHOT),
        closed_journal_sha256: pin(JOURNAL),
        first_height: FIRST,
        predecessor: pin(PREDECESSOR),
        successor: pin(SUCCESSOR),
        services: pin(SERVICES),
        draft_sha256: pin(DRAFT),
    }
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
        if self.scope != scope()
            || [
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
            return Err("unreviewed Taira migration scope, roster or evidence".into());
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
        receipt.signatures()?;
        Ok(receipt)
    }
}

/// One unsigned, independently reproducible request. Preparing it neither
/// qualifies the release nor grants authority to use it.
pub struct Request(Statement);

impl Request {
    /// Bind the exact reviewed, still-unqualified draft to separately reviewed
    /// qualification evidence, the runtime release and complete release package.
    ///
    /// # Errors
    /// Refuses any other draft, cut, committee, signing order or absent evidence.
    pub fn prepare(
        draft: &ChangeSetV1,
        committee: &[PublicKey],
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
            || draft.effective_height != FIRST
            || draft.qualification != [0; 32]
            || draft.predecessor.0 != pin(PREDECESSOR)
            || draft.successor.0 != pin(SUCCESSOR)
            || draft.publish.len() != 7
            || profiles.next() != Some(pin(SERVICES))
            || profiles.next().is_some()
            || <[u8; 32]>::from(Sha256::digest(
                norito::encode_canonical(draft).map_err(|e| e.to_string())?,
            )) != pin(DRAFT)
        {
            return Err("unreviewed Taira runtime migration draft".into());
        }
        let roster: &[PublicKey; 4] = committee
            .try_into()
            .map_err(|_| "expected four Taira seats")?;
        let statement = Statement {
            scope: scope(),
            committee: (*roster).clone(),
            runtime_release,
            package_sha256,
            qualification,
        };
        statement.check()?;
        Ok(Self(statement))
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
    qualification: [u8; 32],
) -> Result<(), String> {
    let mut journal = Journal {
        revert: BTreeMap::new(),
        blocks: BTreeMap::new(),
    };
    for (id, row) in rows {
        let change = &row.change_set;
        if let ChangeSetStatusV1::Activated(at) = row.status
            && (at == FIRST
                || change.successor.0 == pin(SUCCESSOR)
                || change.predecessor.0 == pin(PREDECESSOR))
        {
            return Err("conflicting Taira migration provenance".into());
        }
        if row.approved_height > LAST {
            if matches!(row.status, ChangeSetStatusV1::Activated(at) if at <= LAST) {
                return Err("backdated Taira runtime decision".into());
            }
            continue;
        }
        if journal.blocks.len() == 5
            || !matches!(row.status, ChangeSetStatusV1::Activated(at) if at <= LAST)
            || change.qualification == qualification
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

pub(super) fn target(network: NetworkId, id: SelectionId) -> bool {
    network.as_bytes() == &TAIRA_NETWORK_ID_V1 && id.0 == pin(SUCCESSOR)
}

pub(super) struct Retained {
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

/// Only inspect an already authenticated World. The importer and Kura retain
/// responsibility for matching its exact source, snapshot and fork at startup.
pub(super) fn read(
    world: &impl WorldReadOnly,
    network: NetworkId,
    height: u64,
    catalog: &super::ReleaseCatalog,
) -> Result<Option<Retained>, String> {
    let path: StatePath = CERTIFICATE_PATH
        .parse()
        .expect("fixed Taira migration path");
    let Some(raw) = world.smart_contract_state().get(&path) else {
        return Ok(None);
    };
    if network.as_bytes() != &TAIRA_NETWORK_ID_V1 || height < FIRST {
        return Err("foreign or premature Taira runtime migration receipt".into());
    }
    let receipt = Certificate::read(raw)?;
    closed_journal(
        world.runtime_change_sets().iter(),
        receipt.statement.qualification,
    )?;
    check_profiles(world, catalog)?;
    let raw_repair = world
        .smart_contract_state()
        .get("sorafs/repair/certificate")
        .ok_or("missing preceding Taira repair certificate")?;
    repair::verify(raw_repair, &receipt.statement.committee)?;
    Ok(Some(Retained {
        predecessor: SelectionId(pin(PREDECESSOR)),
        repaired: SelectionId(pin(REPAIRED)),
        foundation: SelectionId(pin(REPAIR_PARENT)),
    }))
}

#[cfg(test)]
#[path = "taira_migration/tests.rs"]
mod tests;
