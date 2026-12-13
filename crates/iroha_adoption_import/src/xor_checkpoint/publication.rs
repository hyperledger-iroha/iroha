//! The one-time, offline XOR checkpoint exchange. Only the archived predecessor
//! verifier can authenticate the original World. Its independently retained
//! export pin is a required input here. A row count or a self-reported digest
//! inside a file cannot authenticate that file.
//!
//! Stage a single immutable Norito image, including the claim table. Compare it
//! with an independent export of the restored destinations before proposing the
//! adoption parameter. A staging image is never itself a node startup snapshot.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    num::NonZeroU64,
    path::Path,
};

use iroha_claim_issuer::{
    BurnRemark, ClaimService, FreezeAnchor, FrozenRecipients, Lookup, ServiceError, Sora2TxHash,
    custody, validate_signing_account,
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    Identifiable, NetworkId,
    account::{AccountController, AccountId, commitment::AccountClass},
    asset::{AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    parameter::CustomParameter,
    runtime::{
        adoption::{SignedAdoptionAttestationV1, verify_all_adoption_attestations},
        definition::SelectionId,
        lifecycle::{AdoptionRecordV1, committee_digest},
    },
};
use iroha_primitives::numeric::{Numeric, Quantity, XorQuantity};
use norito::{Decode, Encode};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use super::{XorCheckpoint, XorCheckpointError, XorSource};
use crate::{
    AdoptionRekey,
    sora2_claim::{
        ClaimRekey, ClaimStoreRecord, CommittedClaim, DerivedInventory, VerifiedBurns, freeze,
    },
    xor_balances::RetiredXorBalance,
};

type Digest = [u8; 32];

/// Evidence that must be resolved by the corresponding custody owner for each
/// funded bucket. Digests name the reviewed proof artifacts, never private keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::AccessV1")]
pub struct Access {
    /// Control or access proof bound to the holder, scope, amount and checkpoint.
    pub control: Digest,
    /// Proof of beneficiary and enforceable release terms for protocol custody only.
    pub release: Option<Digest>,
}

/// The predecessor verifier emits holdings with their independently checked access proofs.
#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::SourceHoldingV1")]
pub struct SourceHolding {
    /// Original canonical account bytes.
    pub owner: Vec<u8>,
    /// Exact original balance bucket.
    pub scope: AssetBalanceScope,
    /// Exact decimal value, without a floating-point conversion.
    pub quantity: Numeric,
    /// Reviewed proof references.
    pub access: Access,
}

#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::SourceBurnV1")]
struct SourceBurn {
    hash: Digest,
    index: u32,
    block: u64,
    version: u64,
    amount: Numeric,
    recipient: String,
}

/// Successor signing rules and the operator's approved ordinary mint authority.
/// Obtain both from independently reviewed adoption inputs. Read them back
/// from the restored State and the stopped issuer before requesting approval.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::SigningPolicyV1")]
pub struct SigningPolicy {
    /// Exact successor `crypto_admission_policy_v1` parameter.
    pub crypto: CryptoAdmissionPolicyV1,
    /// Authorized single-key Minamoto account for XOR claims.
    pub issuer: AccountId,
}

impl SigningPolicy {
    fn check_issuer(&self) -> Result<(), ExchangeError> {
        validate_signing_account(&self.crypto, &self.issuer, None)
            .map_err(|_| Evidence("ineligible XOR claim issuer"))
    }

    fn check_accounts(
        &self,
        checkpoint: &XorCheckpoint,
        frozen: &FrozenRecipients,
    ) -> Result<(), ExchangeError> {
        self.check_issuer()?;
        // The exact controller records include funded owners and historical
        // claim recipients, including holds. Protocol custody uses Access.
        for (id, controller) in checkpoint.controllers() {
            let account = AccountId::from_id_bytes(*id);
            validate_signing_account(&self.crypto, &account, controller.multisig_policy())
                .map_err(|_| Evidence("ineligible mapped XOR controller"))?;
        }
        // Version 2 single-key burns can lack both a holding and a mapped
        // controller. A version 2 multisig reveals no members. Its registered
        // opening is mandatory at issuance, even if it has no balance here.
        for burn in frozen.rows().filter(|burn| burn.version == 2) {
            if let Lookup::Resolved(payment) = frozen.lookup(burn.hash)
                && let iroha_claim_issuer::ClaimRecipient::SingleKey(id) = payment.recipient
            {
                validate_signing_account(&self.crypto, &AccountId::from_id_bytes(id), None)
                    .map_err(|_| Evidence("ineligible XOR claim recipient"))?;
            }
        }
        Ok(())
    }
}

/// Authenticated inputs from both chains and the stopped issuer. The archived
/// verifier owns extraction and completeness, including the selected definition,
/// stored supply and the ledger height of every holding.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::SourceV1")]
pub struct Export {
    anchor: FreezeAnchor,
    predecessor_world_root: Digest,
    definition: AssetDefinitionId,
    supply: XorQuantity,
    // Independent proposed definition after re-keying, including ownership,
    // mintability, precision and the scope policy. Never infer it from read-back.
    target_definition: AssetDefinition,
    signing: SigningPolicy,
    holdings: Vec<SourceHolding>,
    derived_count: u64,
    derived_digest: Digest,
    burns: Vec<SourceBurn>,
    mints: Vec<CommittedClaim>,
    reservations: Vec<ClaimStoreRecord>,
}

/// Identifies one immutable export. Obtain this from the authenticated
/// predecessor verification result, independently of the supplied file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportPin {
    /// Exact file size. Used to bound the read before decoding.
    pub length: u64,
    /// Domain-separated SHA-256 over the complete canonical export.
    pub digest: Digest,
}

/// An error prevents release of an approval or a usable staged image.
#[derive(Debug, Error)]
pub enum ExchangeError {
    /// Storage failure. Retain any existing valid publication.
    #[error(transparent)]
    Storage(#[from] std::io::Error),
    /// Canonical Norito failure.
    #[error(transparent)]
    Wire(#[from] norito::Error),
    /// A ledger or claim invariant failed.
    #[error(transparent)]
    Inventory(#[from] XorCheckpointError),
    /// The frozen table cannot be produced or verified.
    #[error(transparent)]
    Claims(#[from] ServiceError),
    /// Incomplete, conflicting or unauthenticated evidence.
    #[error("inconsistent checkpoint evidence: {0}")]
    Evidence(&'static str),
}

use ExchangeError::Evidence;

fn digest(domain: &[u8], parts: &[&[u8]]) -> Digest {
    let mut hash = Sha256::new();
    hash.update(domain);
    for bytes in parts {
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

impl ExportPin {
    /// Compute the pin at the trusted exporter, after verifying the predecessor root.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            length: bytes.len() as u64,
            digest: digest(b"iroha:minamoto:xor-source:v1", &[bytes]),
        }
    }
}

impl Export {
    /// Package verified source rows with the independently reviewed
    /// post-rekey XOR definition, successor crypto policy and issuer. The pin
    /// binds all of their canonical bytes.
    ///
    /// # Errors
    /// Refuses a different checkpoint, definition ID or supply and any
    /// missing or extra access proof.
    pub fn encode_source(
        anchor: FreezeAnchor,
        predecessor_world_root: Digest,
        source: XorSource<'_>,
        target_definition: AssetDefinition,
        signing: SigningPolicy,
        mut access: BTreeMap<(Vec<u8>, AssetBalanceScope), Access>,
    ) -> Result<Vec<u8>, ExchangeError> {
        if anchor.checkpoint < 2
            || anchor.checkpoint != source.height.get()
            || anchor.checkpoint != source.derived.height
            || predecessor_world_root == [0; 32]
        {
            return Err(Evidence("source height or root"));
        }
        if target_definition.id() != source.definition
            || target_definition.total_quantity() != source.total.as_quantity()
        {
            return Err(Evidence("proposed XOR definition or supply"));
        }
        super::validate_network_currency(
            &target_definition,
            anchor.checkpoint,
            source.holdings.iter().map(|row| row.scope),
        )?;
        signing.check_issuer()?;
        let mut holdings = Vec::new();
        for row in source.holdings {
            if row.definition != *source.definition {
                return Err(Evidence("asset definition"));
            }
            let proof = access
                .remove(&(row.retired.clone(), row.scope))
                .ok_or(Evidence("missing or repeated access proof"))?;
            holdings.push(SourceHolding {
                owner: row.retired,
                scope: row.scope,
                quantity: row.amount,
                access: proof,
            });
        }
        if !access.is_empty() {
            return Err(Evidence("extraneous access proof"));
        }
        holdings.sort_by(|a, b| (&a.owner, a.scope).cmp(&(&b.owner, b.scope)));
        let burns = source
            .burns
            .in_table_order()
            .into_iter()
            .map(|burn| SourceBurn {
                hash: *burn.sora2_tx_hash.as_bytes(),
                index: burn.burn_index,
                block: burn.sora2_block,
                version: burn.version,
                amount: burn.amount.clone(),
                recipient: burn.recipient.to_string(),
            })
            .collect();
        let mut mints = source.mints.to_vec();
        mints.sort();
        let mut reservations = source.reservations.to_vec();
        reservations
            .sort_by(|a, b| (&a.sora2_tx_hash, a.claimed).cmp(&(&b.sora2_tx_hash, b.claimed)));
        Ok(norito::encode_canonical(&Self {
            anchor,
            predecessor_world_root,
            definition: source.definition.clone(),
            supply: source.total.clone(),
            target_definition,
            signing,
            holdings,
            derived_count: source.derived.count,
            derived_digest: source.derived.sha256,
            burns,
            mints,
            reservations,
        })?)
    }

    /// Verify the independent export pin before decoding. Recompute every mapped
    /// account and claim and check access coverage, including protocol custody.
    ///
    /// # Errors
    /// Rejects different bytes, missing proofs, inconsistent holdings and unresolved payments.
    pub fn read(
        reader: impl Read,
        expected: ExportPin,
        rekey: &AdoptionRekey,
    ) -> Result<PreparedImport, ExchangeError> {
        custody::check_size::<Self>(expected.length)?;
        let mut bytes = Vec::new();
        reader
            .take(expected.length.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if ExportPin::of(&bytes) != expected {
            return Err(Evidence("source pin"));
        }
        let export: Self = norito::decode_canonical(&bytes)?;
        if norito::encode_canonical(&export)? != bytes {
            return Err(Evidence("noncanonical export"));
        }
        let anchor = export.anchor;
        if anchor.checkpoint < 2 || export.predecessor_world_root == [0; 32] {
            return Err(Evidence("invalid checkpoint"));
        }
        if export.target_definition.id() != &export.definition
            || export.target_definition.total_quantity() != export.supply.as_quantity()
        {
            return Err(Evidence("inconsistent pinned XOR definition"));
        }
        super::validate_network_currency(
            &export.target_definition,
            anchor.checkpoint,
            export.holdings.iter().map(|row| row.scope),
        )?;
        let derived = DerivedInventory {
            height: anchor.checkpoint,
            count: export.derived_count,
            sha256: export.derived_digest,
        };
        let burns = export
            .burns
            .into_iter()
            .map(|burn| BurnRemark {
                sora2_tx_hash: Sora2TxHash::from_bytes(burn.hash),
                burn_index: burn.index,
                sora2_block: burn.block,
                amount: burn.amount,
                version: burn.version,
                recipient: burn.recipient.into(),
            })
            .collect::<Vec<_>>();
        let burns = VerifiedBurns::new(&burns).map_err(|_| Evidence("burn history"))?;
        let mut access = BTreeMap::new();
        let mut holdings = Vec::new();
        for row in export.holdings {
            let id = rekey
                .rekey(&row.owner)
                .map_err(|_| Evidence("holding owner"))?;
            if row.access.control == [0; 32]
                || row.access.release == Some([0; 32])
                || row.access.release.is_some() != (id.class() == AccountClass::Protocol)
            {
                return Err(Evidence("control or release proof"));
            }
            let target = AssetId::with_scope(
                export.definition.clone(),
                AccountId::from_id_bytes(id),
                row.scope,
            );
            if access.insert(target, row.access).is_some() {
                return Err(Evidence("repeated access proof"));
            }
            holdings.push(RetiredXorBalance {
                retired: row.owner,
                definition: export.definition.clone(),
                scope: row.scope,
                amount: row.quantity,
            });
        }
        let checkpoint = XorCheckpoint::prepare(
            XorSource {
                height: NonZeroU64::new(anchor.checkpoint).ok_or(Evidence("zero height"))?,
                definition: &export.definition,
                total: &export.supply,
                holdings,
                derived: &derived,
                burns: &burns,
                mints: &export.mints,
                reservations: &export.reservations,
            },
            rekey,
        )?;
        let mapping = ClaimRekey::attested(rekey, &derived, anchor.checkpoint)
            .map_err(XorCheckpointError::Inventory)?;
        let frozen = freeze(anchor, &burns, &checkpoint.claims().exclusions, &mapping)?;
        export.signing.check_accounts(&checkpoint, &frozen)?;
        let rows = checkpoint
            .accounts()
            .rows()
            .iter()
            .map(|row| (row.retired.clone(), AccountId::from_id_bytes(row.new_id)))
            .collect::<Vec<_>>();
        let table = norito::encode_canonical(&rows)?;
        let mapping_digest = digest(
            b"iroha:minamoto:account-mapping:v1",
            &[&table, &derived.sha256],
        );
        Ok(PreparedImport {
            checkpoint,
            frozen,
            target_definition: export.target_definition,
            signing: export.signing,
            source: expected.digest,
            mapping_digest,
            predecessor_world_root: export.predecessor_world_root,
            access,
        })
    }
}

/// Canonical material for the stopped target writer. The claim table has no
/// mint instructions. No predecessor account decoder is needed to read holdings.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::TargetV1")]
pub struct Target {
    /// Independently stored asset definition and supply.
    pub definition: AssetDefinition,
    /// Successor crypto admission and authorized issuer from independent read-back.
    pub signing: SigningPolicy,
    /// Actual imported balances, ordered by complete State key.
    pub balances: Vec<(AssetId, Quantity)>,
    /// Signing accounts only, including mapped unpaid recipients.
    pub controllers: Vec<(AccountId, AccountController)>,
    /// Scope-specific proof references read back from custody records.
    pub access: Vec<(AssetId, Access)>,
    /// Frozen recipient and payment inventory read back from the issuer.
    pub claims: Vec<u8>,
    /// Archived execution evidence only. Never loaded by the issuer or ledger.
    pub rejected: Vec<CommittedClaim>,
}

/// Verified handoff from a ratified adoption record to the stopped ledger and
/// claim issuer. Neither the payment table nor the XOR definition can be
/// replaced by caller-provided data between verification and provisioning.
pub struct ApprovedTarget {
    target: Target,
    frozen: FrozenRecipients,
}

impl ApprovedTarget {
    /// Independently reconciled image approved by the adopting committee.
    #[must_use]
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The verified lookup. Retain its digest with the operator's authenticated
    /// restart configuration, separately from the file it authenticates.
    #[must_use]
    pub fn recipients(&self) -> &FrozenRecipients {
        &self.frozen
    }

    /// Provision the single issuer at adoption, pinning the ratified claim
    /// inventory, XOR definition and authorized issuer. Later restarts use
    /// [`ClaimService::open`] with the same approved identity.
    ///
    /// # Errors
    /// Refuses an existing directory or an incomplete durable publication.
    pub fn initialize_issuer(self, directory: &Path) -> Result<ClaimService, ServiceError> {
        let digest = self.frozen.digest();
        ClaimService::initialize(
            directory,
            self.frozen,
            digest,
            self.target.definition.id().clone(),
            self.target.signing.issuer,
        )
    }
}

/// A complete candidate, still lacking target read-back and governance approval.
pub struct PreparedImport {
    checkpoint: XorCheckpoint,
    frozen: FrozenRecipients,
    target_definition: AssetDefinition,
    signing: SigningPolicy,
    source: Digest,
    mapping_digest: Digest,
    predecessor_world_root: Digest,
    access: BTreeMap<AssetId, Access>,
}

impl PreparedImport {
    /// Build the stopped ledger and issuer writers' input from pinned sources only.
    ///
    /// # Errors
    /// Rejects a different definition or stored supply before writing anything.
    pub fn target(&self) -> Result<Target, ExchangeError> {
        let definition = self.target_definition.clone();
        let snapshot = &self.checkpoint;
        let balances: Vec<_> = snapshot
            .balances()
            .balances()
            .iter()
            .map(|(id, q)| (id.clone(), q.as_quantity().clone()))
            .collect();
        snapshot.reconcile(
            &definition,
            balances.iter().cloned(),
            snapshot.controllers(),
            snapshot.claims(),
        )?;
        Ok(Target {
            definition,
            signing: self.signing.clone(),
            balances,
            controllers: snapshot
                .controllers()
                .iter()
                .map(|(id, controller)| (AccountId::from_id_bytes(*id), controller.clone()))
                .collect(),
            access: self
                .access
                .iter()
                .map(|(id, proof)| (id.clone(), *proof))
                .collect(),
            claims: self.frozen.as_bytes().to_vec(),
            rejected: snapshot.claims().rejected.clone(),
        })
    }

    /// Produce the proposed record only from a complete read-back. The successor
    /// root comes from the restored State commitment, never a hash of this subset.
    ///
    /// # Errors
    /// A changed scope, quantity, controller, access receipt, claim or checkpoint refuses approval.
    pub fn reconcile(
        &self,
        readback: &Target,
        network: NetworkId,
        imported_state_root: Digest,
        selection: SelectionId,
        committee: &[PublicKey],
    ) -> Result<AdoptionRecordV1, ExchangeError> {
        let anchor = self.frozen.anchor();
        if *network.as_bytes() != anchor.network || imported_state_root == [0; 32] {
            return Err(Evidence("target network or root"));
        }
        if readback.signing != self.signing {
            return Err(Evidence("successor signing policy or issuer"));
        }
        let controllers: BTreeMap<_, _> = readback
            .controllers
            .iter()
            .map(|(id, controller)| (*id.id_bytes(), controller.clone()))
            .collect();
        if controllers.len() != readback.controllers.len() {
            return Err(Evidence("duplicate controller"));
        }
        self.checkpoint.reconcile(
            &readback.definition,
            readback.balances.iter().cloned(),
            &controllers,
            self.checkpoint.claims(),
        )?;
        if !self
            .access
            .iter()
            .eq(readback.access.iter().map(|(id, proof)| (id, proof)))
        {
            return Err(Evidence("custody read-back"));
        }
        // Compare canonical bytes rather than identifier equality. A change
        // to the definition's owner or mint policy need not change its ID.
        let wire = norito::encode_canonical(readback)?;
        let expected = self.target()?;
        if norito::encode_canonical(&expected)? != wire {
            return Err(Evidence("noncanonical target"));
        }
        let authorization = digest(
            b"iroha:minamoto:xor-adoption:v1",
            &[
                &self.source,
                &self.mapping_digest,
                &self.frozen.digest(),
                &wire,
            ],
        );
        let record = AdoptionRecordV1 {
            network,
            height: anchor.checkpoint,
            block_hash: anchor.checkpoint_hash,
            predecessor_world_root: self.predecessor_world_root,
            imported_state_root,
            committee: committee_digest(committee).map_err(|_| Evidence("checkpoint committee"))?,
            selection,
            authorization,
        };
        record.approval_parameter().map_err(Evidence)?;
        Ok(record)
    }

    /// Reconstruct a clean target from the durable publication. Approval must
    /// come from authenticated governance State. Also verify every adopting
    /// member's statement. A matching file alone cannot authorize adoption.
    ///
    /// # Errors
    /// Missing or changed approval, unreadable file or incomplete committee coverage.
    pub fn reopen(
        &self,
        path: &Path,
        approved: &CustomParameter,
        committee: &[PublicKey],
        signatures: &[SignedAdoptionAttestationV1],
    ) -> Result<ApprovedTarget, ExchangeError> {
        let record = AdoptionRecordV1::from_approval_parameter(approved).map_err(Evidence)?;
        verify_all_adoption_attestations(&record, committee, signatures)
            .map_err(|_| Evidence("adoption attestations"))?;
        let bytes = custody::read_frame::<Target>(path)?;
        let expected = digest(
            b"iroha:minamoto:xor-adoption:v1",
            &[
                &self.source,
                &self.mapping_digest,
                &self.frozen.digest(),
                &bytes,
            ],
        );
        if expected != record.authorization {
            return Err(Evidence("unapproved target bytes"));
        }
        let target: Target = norito::decode_canonical(&bytes)?;
        if self.reconcile(
            &target,
            record.network,
            record.imported_state_root,
            record.selection,
            committee,
        )? != record
        {
            return Err(Evidence("approval differs from the reproduced record"));
        }
        // Use the pin reproduced from the authenticated export. Never derive
        // the expected digest from the file being opened.
        let frozen = FrozenRecipients::open(&target.claims, self.frozen.digest())?;
        Ok(ApprovedTarget { target, frozen })
    }
}

impl Target {
    /// Publish atomically on the same filesystem without replacing an existing
    /// image. Retrying identical bytes is safe even after a crash during publication.
    ///
    /// # Errors
    /// Inconsistent existing image, I/O failure or an unencodable row.
    pub fn publish(&self, path: &Path) -> Result<(), ExchangeError> {
        let bytes = norito::encode_canonical(self)?;
        custody::check_size::<Self>(bytes.len() as u64)?;
        let destination = path
            .file_name()
            .ok_or(Evidence("missing target file name"))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut counter = 0_u64;
        let (temp, mut file) = loop {
            let temp = parent.join(format!(".xor-stage-{}-{counter}", std::process::id()));
            if temp
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(destination))
            {
                counter += 1;
                continue;
            }
            match custody::create(&temp) {
                Ok(file) => break (temp, file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => counter += 1,
                Err(error) => return Err(error.into()),
            }
        };
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            match fs::hard_link(&temp, path) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error.into()),
            }
            if custody::read_frame::<Self>(path)? != bytes {
                return Err(Evidence("conflicting publication"));
            }
            File::open(parent)?.sync_all()?;
            Ok(())
        })();
        fs::remove_file(temp)?;
        result
    }
}
