//! Durable reservation and exact retransmission against certified history.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    isi::{InstructionBox, mint_burn::MintBox},
    transaction::{Executable, ExecutableBatchItem, signed::SignedTransaction},
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_primitives::numeric::{Quantity, XorQuantity};
use norito::{Decode, Encode};
use sha2::{Digest as _, Sha256};

use super::custody;
use super::{
    BurnRemark, CLAIM_CHAIN_DISCRIMINANT, ClaimRecipient, ClaimRequest, Entitlement, FreezeAnchor,
    FrozenRecipients, IssuanceAccess, Lookup, Remark, Row, ServiceError, Sora2TxHash, Table,
    validate_signing_account,
};
type Digest = [u8; 32];

/// The last mutually consistent certified prefixes the service observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::FinalizedHeadsV1")]
pub struct FinalizedHeads {
    /// Minamoto height.
    pub minamoto: u64,
    /// Minamoto block hash.
    pub minamoto_hash: Digest,
    /// SORA 2 height.
    pub sora2: u64,
    /// SORA 2 block hash.
    pub sora2_hash: Digest,
}

impl FinalizedHeads {
    fn advances(self, last: Self) -> bool {
        let extends = |height, hash, prior, parent| {
            hash != [0; 32]
                && ((height > prior && hash != parent) || (height == prior && hash == parent))
        };
        extends(
            self.minamoto,
            self.minamoto_hash,
            last.minamoto,
            last.minamoto_hash,
        ) && extends(self.sora2, self.sora2_hash, last.sora2, last.sora2_hash)
    }
}

/// The operator's current reservation record for this network and normalized
/// burn. Every new hold increments a durable, nonzero generation. Releasing
/// that hold retains its generation. A later hold must never reuse it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reservation {
    /// Neither previously reserved nor currently held.
    Free,
    /// Latest authenticated hold, including its resolution when available.
    Recorded {
        /// Generation of this hold, starting at one.
        generation: u64,
        /// Verified release binding network, burn and generation. An absent
        /// proof means the hold remains active.
        release_proof: Option<Digest>,
    },
}

/// An actual execution outcome from the verified Minamoto prefix after H.
/// Every receipt must name the signed intent committed at this height.
/// Only an applied mint of the pinned network XOR definition proves payment,
/// and it must match every issuance field. An applied transaction that mints
/// none is ignored: any account may attach a burn hash to any transaction.
/// Rejections are audited even if an unrelated account attempted the claim.
#[derive(Clone, Debug)]
pub struct MintReceipt {
    /// Certified Minamoto block height.
    pub height: u64,
    /// Entrypoint ID from the certified block, independent of the supplied envelope.
    pub transaction_id: Digest,
    /// Original executed transaction including its authorization proof.
    pub transaction: SignedTransaction,
    /// Certified execution status of this transaction.
    pub applied: bool,
    /// Every mint this transaction executed, of any asset, from certified
    /// execution: by its own instructions, a contract or a trigger. Empty for
    /// a rejected transaction.
    pub mints: Vec<(AssetId, Quantity)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::ExecutionV1")]
struct Execution {
    height: u64,
    applied: bool,
    // The entrypoint ID excludes authorization. Preserve the exact signed
    // envelope too, so a proof substitution cannot release a reservation.
    envelope: Digest,
}

struct TransactionIdentity {
    intent: Digest,
    envelope: Digest,
}

/// Exhaustive evidence for one SORA 2 hash in a verified pair of prefixes.
pub struct HistoryView {
    /// The two authenticated tips.
    pub heads: FinalizedHeads,
    /// Every burn for this hash strictly after the frozen SORA 2 block,
    /// including one whose remark cannot be read.
    pub subsequent_burns: Vec<BurnRemark>,
    /// Every transaction carrying this hash strictly after H: the applied ones
    /// with the mints they executed, and the rejections.
    pub receipts: Vec<MintReceipt>,
    /// Canonical envelope hashes independently authenticated as reservations by
    /// prior issuers for this exact network, approval and burn. Each must have
    /// been authorized when reserved. A signature alone is insufficient.
    pub prior_issuer_envelopes: BTreeSet<Digest>,
    /// The issuing application's imported hold status, excluding this journal.
    pub reservation: Reservation,
    /// Last envelope durably reserved for this network and normalized burn
    /// across *all* issuers. Retain even a rejected or expired envelope until
    /// an authenticated replacement. Absence requires a complete shared read.
    pub pending_submission: Option<Vec<u8>>,
}

/// The only evidence permitting replacement of a reserved envelope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supersession {
    /// Certified rejection of the exact prior signed envelope at this height.
    Rejected(u64),
    /// Signed exclusive deadline. The complete certified history through
    /// deadline minus one contains no applied payment.
    Expired(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disposition {
    Live,
    Held,
    Replace(Supersession),
}

impl TransactionIdentity {
    fn disposition(
        &self,
        seen: &BTreeMap<Digest, Execution>,
        height: u64,
        expiry: u64,
    ) -> Disposition {
        let outcome = seen.get(&self.intent);
        if let Some(rejected) = outcome
            && !rejected.applied
            && rejected.envelope == self.envelope
        {
            return Disposition::Replace(Supersession::Rejected(rejected.height));
        }
        if height.saturating_add(1) >= expiry {
            // The certified prefix includes the last possible execution height.
            return Disposition::Replace(Supersession::Expired(expiry));
        }
        if outcome.is_some() {
            // A different witness over the same intent cannot retire our envelope.
            return Disposition::Held;
        }
        Disposition::Live
    }
}

/// Atomic comparison and reservation in the operator's shared payment store.
/// The key is always (network, burn), independent of the issuer, approval,
/// claimant, authorization proof or local journal directory.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SubmissionRequest<'a> {
    /// Pinned lineage including the exact network.
    pub anchor: FreezeAnchor,
    /// Governance-approved recipient inventory digest.
    pub approval: Digest,
    /// Exact certified tips for the expected reservation and payment history.
    pub heads: FinalizedHeads,
    /// Normalized source transaction.
    pub burn: Sora2TxHash,
    /// Authenticated imported hold or release status checked at these tips.
    pub reservation: Reservation,
    /// Exact shared bytes observed in [`HistoryView`], or verified absence.
    pub expected: Option<&'a [u8]>,
    /// Required exactly when replacing different shared bytes.
    pub supersession: Option<Supersession>,
    /// Canonical signed bytes to reserve or reconfirm for retransmission.
    pub signed: &'a [u8],
}

/// Trusted boundary to the operator's authenticated history readers. Implementors
/// must check finality, network, descent from both pinned heads and completeness
/// through current certified tips. An issuer signature alone proves none of these.
/// When the issuer changes, authenticate the exact historical reservations
/// against the authorization in force at each reservation. Preserve those
/// hashes across issuer changes. A new issuer may retire a previous issuer's
/// envelope after certified rejection or expiry but never retransmit it.
/// The reader also authenticates the complete hold/release sequence for
/// this hash, including changes missed by a disconnected issuer. A release
/// must bind the latest hold generation and establish the
/// absence of a pending or completed payment in the operator database and
/// archived predecessor histories. Honor every authenticated recovery hold
/// until its operator-approved recipient evidence is verified. Never infer a
/// release from missing history. Refuse incomplete reads, uncertain hashes, an
/// unreadable hash on an applied network XOR mint (even for another row) and
/// stale service snapshots. A mint of another asset never refuses a read.
pub trait CertifiedHistory {
    /// Return one coherent, verified cut for `burn`.
    ///
    /// # Errors
    /// Return [`ServiceError::Evidence`] if any requirement cannot be established.
    fn verify_extension(
        &self,
        anchor: FreezeAnchor,
        previous: FinalizedHeads,
        burn: Sora2TxHash,
    ) -> Result<HistoryView, ServiceError>;

    /// Authenticate this exact mint at the certified heads from [`Self::verify_extension`].
    /// Verify the live issuer's authority and mint permission, the global network
    /// XOR definition and the recipient's ability to receive and use the exact
    /// resulting balance. Include admission, applicable limits, usage rules and
    /// rekey history. An unregistered single-key recipient must qualify for
    /// implicit creation. A multisig must already be registered at these heads.
    /// A retained record of a retired account cannot establish current access.
    ///
    /// Return the committed crypto policy and, for a multisig, the actual live
    /// controller policy from that same State. Never substitute a remark, a
    /// frozen policy, node configuration or a later view.
    ///
    /// # Errors
    /// Return [`ServiceError::Evidence`] for denied access, missing proof,
    /// inconsistent or stale heads, or an incomplete State read.
    fn verify_issuance(
        &self,
        heads: FinalizedHeads,
        issuer: &AccountId,
        destination: &AssetId,
        amount: &XorQuantity,
    ) -> Result<IssuanceAccess, ServiceError>;

    /// Atomically compare the active approval, lineage, certified tips,
    /// payment exclusions (including the hold generation and release proof)
    /// and exact expected envelope with the authoritative
    /// state. Refuse a competing change, an applied network XOR mint for this
    /// burn, a hold or any unverified supersession. Commit the signed bytes
    /// durably before returning those exact bytes, including on identical
    /// retries.
    ///
    /// All issuer instances must serialize on the same (network, burn) row.
    /// Preserve prior reservations and certified outcomes for audit. Never
    /// submit a transaction here or clear a row on timeout or transport loss.
    ///
    /// # Errors
    /// Return an error on a stale read, ambiguity, or failure to establish
    /// durable exclusivity. The issuer recovers with a new verified read.
    fn reserve_submission(&self, request: SubmissionRequest<'_>) -> Result<Vec<u8>, ServiceError>;
}

/// The only permitted action after processing a claim request.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The source has no such burn.
    Missing,
    /// An ineligible, late v1, ambiguous or misdirected claim needs review.
    Review,
    /// A reservation or unresolved payment precludes signing.
    Held,
    /// Paid by H or confirmed paid since H.
    Paid,
    /// Submit these exact canonical signed bytes. Retries recover the same
    /// bytes until a certified outcome or proven expiry without payment.
    Submit(Vec<u8>),
}

#[derive(Debug, Default, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::EntryV1")]
struct Entry {
    // The frozen table already binds historical burns. Pin every admitted
    // post-cutoff burn on its first observation.
    later_burn: Option<Digest>,
    observed_through: u64,
    // Generation zero means we have never observed an operator hold. A
    // generation without its own release evidence is still outstanding.
    hold_generation: u64,
    releases: BTreeMap<u64, Digest>,
    signed: Vec<u8>,
    // A local draft may lose the shared compare-and-set race. A confirmed
    // envelope may only be displaced by independent terminal evidence.
    confirmed: bool,
    outcomes: BTreeMap<Digest, Execution>,
}

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::JournalV1")]
struct Journal {
    approval: Digest,
    definition: AssetDefinitionId,
    issuer: AccountId,
    heads: FinalizedHeads,
    records: BTreeMap<Digest, Entry>,
}

impl Entry {
    fn is_held(
        &mut self,
        reservation: Reservation,
        frozen_hold: bool,
    ) -> Result<bool, ServiceError> {
        match reservation {
            Reservation::Recorded {
                generation,
                release_proof: None,
            } => {
                if generation == 0
                    || generation < self.hold_generation
                    || self.releases.contains_key(&generation)
                {
                    return Err(ServiceError::Evidence);
                }
                self.hold_generation = generation;
                Ok(true)
            }
            Reservation::Free => Ok(frozen_hold || self.hold_generation != 0),
            Reservation::Recorded {
                generation,
                release_proof: Some(proof),
            } => {
                if generation == 0 || generation < self.hold_generation || proof == [0; 32] {
                    return Err(ServiceError::Evidence);
                }
                // A restart may skip whole hold/release cycles. Require a
                // stable proof per generation and never recycle old evidence.
                if let Some(previous) = self.releases.get(&generation) {
                    if previous != &proof {
                        return Err(ServiceError::Evidence);
                    }
                } else {
                    if self.releases.values().any(|old| *old == proof) {
                        return Err(ServiceError::Evidence);
                    }
                    self.releases.insert(generation, proof);
                }
                self.hold_generation = generation;
                Ok(false)
            }
        }
    }
}

/// One local issuer. Each operation locks its stable journal and reloads
/// complete local state. Only the shared authority can reserve a submission.
pub struct ClaimService {
    directory: PrivateDirectory,
    frozen: FrozenRecipients,
    definition: AssetDefinitionId,
    issuer: AccountId,
}

impl ClaimService {
    // Core permits a multisig authority to sign only multisig envelopes.
    // A claim transaction directly signs one ordinary network XOR mint.
    fn check_issuer(issuer: &AccountId) -> Result<(), ServiceError> {
        issuer
            .id_bytes()
            .single_key_algorithm()
            .map(|_| ())
            .map_err(|_| ServiceError::Transaction)
    }

    /// Provision once in a **new** directory. A missing journal in an existing
    /// directory must be recovered from durable custody, never reinitialized.
    /// The operator must authenticate the digest and XOR definition against
    /// the adopted checkpoint and the single-key issuer against the issuance policy.
    /// Store the immutable recipient table here for issuer-only restarts.
    ///
    /// # Errors
    /// Refuses a pre-existing directory, a different approval or any sync failure.
    pub fn initialize(
        directory: &Path,
        frozen: FrozenRecipients,
        approved_digest: Digest,
        definition: AssetDefinitionId,
        issuer: AccountId,
    ) -> Result<Self, ServiceError> {
        Self::check_issuer(&issuer)?;
        if approved_digest != frozen.digest() {
            return Err(ServiceError::Freeze);
        }
        let anchor = frozen.anchor();
        let journal = Journal {
            approval: approved_digest,
            definition: definition.clone(),
            issuer: issuer.clone(),
            heads: FinalizedHeads {
                minamoto: anchor.checkpoint,
                minamoto_hash: anchor.checkpoint_hash,
                sora2: anchor.cutoff,
                sora2_hash: anchor.cutoff_hash,
            },
            records: BTreeMap::new(),
        };
        let name = directory.file_name().ok_or(ServiceError::Journal)?;
        let parent = directory
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let owner = OwnerDirectory::open(parent)?;
        let bytes = norito::encode_canonical(&journal)?;
        custody::check_size::<Journal>(bytes.len() as u64)?;
        custody::check_size::<Table>(frozen.as_bytes().len() as u64)?;
        // A restart must see the whole initial state, including the lock, or no issuer.
        let directory = owner.publish_private_child(
            name,
            &[
                ("issuer.lock", &[]),
                ("recipients.nrt", frozen.as_bytes()),
                ("journal.nrt", &bytes),
            ],
        )?;
        Ok(Self {
            directory,
            frozen,
            definition,
            issuer,
        })
    }

    /// Restart with the externally pinned approval, XOR definition and issuer.
    ///
    /// # Errors
    /// Rejects missing or corrupt state, unsupported issuers and changed issuance context.
    pub fn open(
        directory: &Path,
        approved_digest: Digest,
        definition: AssetDefinitionId,
        issuer: AccountId,
    ) -> Result<Self, ServiceError> {
        Self::check_issuer(&issuer)?;
        let directory = PrivateDirectory::open(directory)?;
        let bytes = directory.read("recipients.nrt", custody::frame_limit::<Table>())?;
        let frozen = FrozenRecipients::open(&bytes, approved_digest)?;
        let service = Self {
            directory,
            frozen,
            definition,
            issuer,
        };
        let (_lock, _state) = service.load()?;
        Ok(service)
    }

    fn load(&self) -> Result<(File, Journal), ServiceError> {
        let lock = self.directory.open_existing_lock("issuer.lock")?;
        lock.lock()?;
        self.directory.require_same_lock("issuer.lock", &lock)?;
        let bytes = self
            .directory
            .read("journal.nrt", custody::frame_limit::<Journal>())?;
        let journal: Journal = norito::decode_canonical(&bytes)?;
        if journal.approval != self.frozen.digest()
            || journal.definition != self.definition
            || journal.issuer != self.issuer
        {
            return Err(ServiceError::Journal);
        }
        Ok((lock, journal))
    }

    // Only the stable lock owner may replace the journal. The native publisher
    // fences the replacement before a signed envelope can leave this process.
    fn persist(&self, lock: &File, journal: &Journal) -> Result<(), ServiceError> {
        let bytes = norito::encode_canonical(journal)?;
        custody::check_size::<Journal>(bytes.len() as u64)?;
        self.directory.require_same_lock("issuer.lock", lock)?;
        self.directory
            .write_atomic("journal.nrt", &bytes, PublishMode::Replace)?;
        self.directory.require_same_lock("issuer.lock", lock)?;
        Ok(())
    }

    /// Return outstanding local reservations after restart, including holds
    /// and interrupted signing attempts. Reconcile each with [`Self::process`]
    /// before submitting anything. This never reveals unverified signed bytes.
    ///
    /// # Errors
    /// Rejects unavailable storage, corrupt records and changes of context.
    pub fn pending(&self) -> Result<Vec<Sora2TxHash>, ServiceError> {
        let (_lock, state) = self.load()?;
        Ok(state
            .records
            .iter()
            .filter(|(_, entry)| !entry.outcomes.values().any(|receipt| receipt.applied))
            .map(|(hash, _)| Sora2TxHash::from_bytes(*hash))
            .collect())
    }

    /// Reconcile one request and, only when necessary, sign a new payment.
    /// The signer must be side-effect free apart from signing. It never submits,
    /// schedules or stores a transaction. A crash before publication leaves
    /// the reservation recoverable. A crash after publication always recovers
    /// the same signed bytes until the original outcome is certified or the
    /// exclusive signed height deadline passes with verified non-inclusion.
    /// Every new payment must set `expires_at_height` beyond the next block.
    /// Both signing and retransmission require the issuer's current mint authority.
    /// A wall-clock timeout or an unavailable endpoint never unlocks a hash.
    ///
    /// # Errors
    /// Refuses invalid history, unverified issuance access, conflicting mints, invalid signatures,
    /// inconsistent journal state and I/O failures without issuing a payment.
    pub fn process(
        &self,
        request: ClaimRequest<'_>,
        history: &impl CertifiedHistory,
        sign: impl FnOnce(&Entitlement) -> Result<SignedTransaction, ServiceError>,
    ) -> Result<Outcome, ServiceError> {
        let Some(hash) = Sora2TxHash::normalize(request.sora2_tx_hash) else {
            return Ok(Outcome::Missing);
        };
        let (lock, mut state) = self.load()?;
        let anchor = self.frozen.anchor();
        let view = history.verify_extension(anchor, state.heads, hash)?;
        let key = *hash.as_bytes();
        if !view.heads.advances(state.heads) {
            return Err(ServiceError::Evidence);
        }
        // Even an otherwise valid lookup for a missing or held claim must
        // never allow a retry to submit against an older certified prefix.
        if state.heads != view.heads {
            state.heads = view.heads;
            self.persist(&lock, &state)?;
        }
        let (lookup, later_burn) = self.resolve(hash, &view)?;
        if let Some(previous) = state.records.get(&key)
            && previous.later_burn != later_burn
        {
            return Err(ServiceError::Evidence);
        }
        let payment = match lookup {
            Lookup::Consumed => {
                for receipt in &view.receipts {
                    // A burn paid by H cannot be paid again after it.
                    if self.pays_xor(receipt)? {
                        return Err(ServiceError::Evidence);
                    }
                }
                return Ok(Outcome::Paid);
            }
            Lookup::Missing => return Ok(Outcome::Missing),
            Lookup::Review => return Ok(Outcome::Review),
            Lookup::Resolved(payment) => payment,
        };
        if request.mismatched_recipient(&payment.recipient).is_some() {
            return Ok(Outcome::Review);
        }
        let destination = AssetId::new(
            self.definition.clone(),
            AccountId::from_id_bytes(payment.recipient.id()),
        );
        let seen = self.outcomes(&view, &payment, &destination)?;
        let entry = state.records.entry(key).or_default();
        if entry
            .outcomes
            .iter()
            .any(|(id, result)| seen.get(id) != Some(result))
        {
            return Err(ServiceError::Evidence);
        }
        if seen.iter().any(|(id, result)| {
            result.height <= entry.observed_through && !entry.outcomes.contains_key(id)
        }) {
            return Err(ServiceError::Evidence);
        }
        entry.observed_through = view.heads.minamoto;
        entry.later_burn = later_burn;
        entry.outcomes.clone_from(&seen);
        if seen.values().any(|result| result.applied) {
            entry.signed.clear();
            entry.confirmed = false;
            self.persist(&lock, &state)?;
            return Ok(Outcome::Paid);
        }
        let frozen_hold = self.frozen.table.reserved.binary_search(&key).is_ok();
        if entry.is_held(view.reservation, frozen_hold)? {
            self.persist(&lock, &state)?;
            return Ok(Outcome::Held);
        }
        let expected = view.pending_submission.as_deref();
        let classify = |bytes: &[u8]| self.disposition(bytes, &payment, &destination, &seen, &view);
        let local = (!entry.signed.is_empty())
            .then(|| classify(&entry.signed))
            .transpose()?;
        let shared = if expected == Some(entry.signed.as_slice()) && local.is_some() {
            local
        } else {
            expected.map(classify).transpose()?
        };
        if entry.confirmed
            && (expected.is_none()
                || (expected != Some(entry.signed.as_slice())
                    && !matches!(local, Some(Disposition::Replace(_)))))
        {
            return Err(ServiceError::Evidence);
        }
        let supersession = match shared {
            Some(Disposition::Live | Disposition::Held) => {
                // A competing issuer may have won while our local draft was
                // being signed. Recover its exact bytes without signing again.
                entry.signed.clone_from(
                    view.pending_submission
                        .as_ref()
                        .ok_or(ServiceError::Evidence)?,
                );
                entry.confirmed = true;
                None
            }
            Some(Disposition::Replace(proof)) => Some(proof),
            None => None,
        };
        if shared == Some(Disposition::Held)
            || (shared.is_none() && local == Some(Disposition::Held))
        {
            self.persist(&lock, &state)?;
            return Ok(Outcome::Held);
        }
        if shared != Some(Disposition::Live) && local != Some(Disposition::Live) {
            entry.signed.clear();
            entry.confirmed = false;
        }
        let mut bytes = entry.signed.clone();
        self.persist(&lock, &state)?;
        // Keep the reconciled hold history and any live envelope even when
        // current access prevents submission. Retry only after fresh proof.
        let access =
            history.verify_issuance(view.heads, &self.issuer, &destination, &payment.amount)?;
        validate_signing_account(&access.crypto, &self.issuer, None)?;
        let registered = access.registered_multisig.as_ref();
        validate_signing_account(&access.crypto, destination.account(), registered)?;
        if let ClaimRecipient::Multisig {
            policy: Some(approved),
            ..
        } = &payment.recipient
            && registered != Some(approved)
        {
            return Err(ServiceError::Evidence);
        }
        if bytes.is_empty() {
            let tx = sign(&payment)?;
            let (identity, expiry) = self.check_tx(&tx, &payment, &destination, None)?;
            if seen.contains_key(&identity.intent)
                || expiry <= view.heads.minamoto.saturating_add(1)
            {
                return Err(ServiceError::Transaction);
            }
            bytes = norito::encode_canonical(&tx)?;
            state
                .records
                .get_mut(&key)
                .ok_or(ServiceError::Journal)?
                .signed
                .clone_from(&bytes);
            self.persist(&lock, &state)?;
        }
        let reserved = history.reserve_submission(SubmissionRequest {
            anchor,
            approval: state.approval,
            heads: view.heads,
            burn: hash,
            reservation: view.reservation,
            expected,
            supersession,
            signed: &bytes,
        })?;
        if reserved != bytes {
            return Err(ServiceError::Evidence);
        }
        let entry = state.records.get_mut(&key).ok_or(ServiceError::Journal)?;
        if !entry.confirmed {
            entry.confirmed = true;
            self.persist(&lock, &state)?;
        }
        self.directory.require_same_lock("issuer.lock", &lock)?;
        Ok(Outcome::Submit(bytes))
    }

    fn disposition(
        &self,
        bytes: &[u8],
        payment: &Entitlement,
        destination: &AssetId,
        seen: &BTreeMap<Digest, Execution>,
        view: &HistoryView,
    ) -> Result<Disposition, ServiceError> {
        let tx: SignedTransaction = norito::decode_canonical(bytes)?;
        let (id, expiry) = self.check_tx(&tx, payment, destination, Some(view))?;
        let disposition = id.disposition(seen, view.heads.minamoto, expiry);
        if tx.authority() != &self.issuer && disposition == Disposition::Live {
            return Ok(Disposition::Held);
        }
        Ok(disposition)
    }

    fn outcomes(
        &self,
        view: &HistoryView,
        payment: &Entitlement,
        destination: &AssetId,
    ) -> Result<BTreeMap<Digest, Execution>, ServiceError> {
        let mut seen = BTreeMap::new();
        let mut paid = false;
        for receipt in &view.receipts {
            if receipt.height <= self.frozen.anchor().checkpoint
                || receipt.height > view.heads.minamoto
            {
                return Err(ServiceError::Evidence);
            }
            let pays = self.pays_xor(receipt)?;
            if receipt.applied && !pays {
                continue;
            }
            let identity = if receipt.applied {
                let (identity, expiry) = self
                    .check_tx(&receipt.transaction, payment, destination, Some(view))
                    .map_err(|_| ServiceError::Evidence)?;
                let mut executed = receipt
                    .mints
                    .iter()
                    .filter(|(asset, _)| asset.definition() == &self.definition);
                let exact = executed.next().is_some_and(|(asset, amount)| {
                    asset == destination && amount == payment.amount.as_quantity()
                }) && executed.next().is_none();
                if !exact || paid || receipt.height >= expiry {
                    return Err(ServiceError::Evidence);
                }
                paid = true;
                identity
            } else {
                // A certified refusal may itself be due to the authority,
                // mint details or expiry. It cannot consume this entitlement.
                self.check_identity(&receipt.transaction, payment.hash)
                    .map_err(|_| ServiceError::Evidence)?
            };
            let result = Execution {
                height: receipt.height,
                applied: receipt.applied,
                envelope: identity.envelope,
            };
            if receipt.transaction_id != identity.intent
                || seen.insert(identity.intent, result).is_some()
            {
                return Err(ServiceError::Evidence);
            }
        }
        Ok(seen)
    }

    /// Whether this transaction paid network XOR. The certified execution
    /// decides, because contracts and triggers mint without the envelope
    /// showing it. Refuse execution evidence that contradicts the envelope.
    fn pays_xor(&self, receipt: &MintReceipt) -> Result<bool, ServiceError> {
        let minted = receipt
            .mints
            .iter()
            .any(|(asset, _)| asset.definition() == &self.definition);
        let contradictory = if receipt.applied {
            // An applied envelope executed each of its own instructions.
            !minted && self.mints_xor_directly(&receipt.transaction)
        } else {
            !receipt.mints.is_empty()
        };
        if contradictory {
            return Err(ServiceError::Evidence);
        }
        Ok(minted)
    }

    /// Whether an instruction of the envelope itself mints network XOR.
    fn mints_xor_directly(&self, tx: &SignedTransaction) -> bool {
        let mints = |instruction: &InstructionBox| {
            matches!(
                instruction.as_any().downcast_ref::<MintBox>(),
                Some(MintBox::Asset(mint)) if mint.destination().definition() == &self.definition
            )
        };
        match tx.instructions() {
            Executable::Instructions(instructions) => instructions.iter().any(mints),
            Executable::Batch(items) => items.iter().any(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => mints(instruction),
                ExecutableBatchItem::ContractCall(_) => false,
            }),
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => false,
        }
    }

    fn resolve(
        &self,
        hash: Sora2TxHash,
        view: &HistoryView,
    ) -> Result<(Lookup, Option<Digest>), ServiceError> {
        let historical = self.frozen.lookup(hash);
        if view.subsequent_burns.is_empty() {
            return Ok((historical, None));
        }
        if historical != Lookup::Missing
            || view.subsequent_burns.iter().any(|burn| {
                burn.sora2_tx_hash != hash
                    || burn.sora2_block <= self.frozen.anchor().cutoff
                    || burn.sora2_block > view.heads.sora2
            })
        {
            return Err(ServiceError::Evidence);
        }
        let [burn] = view.subsequent_burns.as_slice() else {
            return Ok((Lookup::Review, None));
        };
        let Remark::Claim {
            version: 2,
            recipient,
        } = burn.remark.as_ref()
        else {
            return Ok((Lookup::Review, None));
        };
        let current = Row {
            hash: *hash.as_bytes(),
            index: burn.burn_index,
            block: burn.sora2_block,
            remark: burn.remark.as_ref().clone(),
            amount: burn.amount.clone(),
            destination: Some(recipient.clone()),
            policy: None,
            review: None,
        };
        let digest = Sha256::new()
            .chain_update(b"iroha:minamoto:finalized-v2-burn:v1\0")
            .chain_update(norito::encode_canonical(&current)?)
            .finalize()
            .into();
        Ok((
            current
                .entitlement()
                .map(Box::new)
                .map_or(Lookup::Review, Lookup::Resolved),
            Some(digest),
        ))
    }

    fn check_identity(
        &self,
        tx: &SignedTransaction,
        burn: Sora2TxHash,
    ) -> Result<TransactionIdentity, ServiceError> {
        let claim = metadata_text(tx, "sora_v2_claim_tx_hash");
        if tx.network_id().map(|id| *id.as_bytes()) != Some(self.frozen.anchor().network)
            || claim.as_deref().and_then(Sora2TxHash::normalize) != Some(burn)
            || tx.verify_signature().is_err()
        {
            return Err(ServiceError::Transaction);
        }
        let identities = tx.canonical_identities()?;
        Ok(TransactionIdentity {
            intent: *identities.entrypoint.hash().as_ref(),
            envelope: *identities.envelope_hash.as_ref(),
        })
    }

    fn check_tx(
        &self,
        tx: &SignedTransaction,
        payment: &Entitlement,
        destination: &AssetId,
        history: Option<&HistoryView>,
    ) -> Result<(TransactionIdentity, u64), ServiceError> {
        let Executable::Instructions(instructions) = tx.instructions() else {
            return Err(ServiceError::Transaction);
        };
        let [instruction] = instructions.as_ref() else {
            return Err(ServiceError::Transaction);
        };
        let Some(MintBox::Asset(mint)) = instruction.as_any().downcast_ref::<MintBox>() else {
            return Err(ServiceError::Transaction);
        };
        if mint.destination() != destination
            || mint.object() != payment.amount.as_quantity()
            || metadata_text(tx, "sora_v2_claim_tx_hash") != Some(payment.hash.to_hex())
            || metadata_text(tx, "sora_nexus_claim_recipient")
                != Some(payment.recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT))
        {
            return Err(ServiceError::Transaction);
        }
        let expiry = tx.expires_at_height()?.ok_or(ServiceError::Transaction)?;
        let identity = self.check_identity(tx, payment.hash)?;
        if tx.authority() != &self.issuer {
            Self::check_issuer(tx.authority())?;
            if !history.is_some_and(|view| view.prior_issuer_envelopes.contains(&identity.envelope))
            {
                return Err(ServiceError::Transaction);
            }
        }
        Ok((identity, expiry))
    }
}

fn metadata_text(tx: &SignedTransaction, key: &str) -> Option<String> {
    norito::json::from_str::<String>(tx.metadata().get(key)?.get()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejection_retires_only_the_exact_envelope_until_expiry() {
        let signed = TransactionIdentity {
            intent: [1; 32],
            envelope: [2; 32],
        };
        let rejected = |envelope| {
            BTreeMap::from([(
                signed.intent,
                Execution {
                    height: 102,
                    applied: false,
                    envelope,
                },
            )])
        };
        let alternate = rejected([3; 32]);
        assert_eq!(signed.disposition(&alternate, 102, 110), Disposition::Held);
        assert_eq!(
            signed.disposition(&alternate, 109, 110),
            Disposition::Replace(Supersession::Expired(110))
        );
        assert_eq!(
            signed.disposition(&rejected(signed.envelope), 102, 110),
            Disposition::Replace(Supersession::Rejected(102))
        );
    }
}
