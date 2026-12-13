//! Durable reservation and exact retransmission against certified history.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    isi::mint_burn::MintBox,
    transaction::{Executable, signed::SignedTransaction},
};
use norito::{Decode, Encode};
use sha2::{Digest as _, Sha256};

use super::custody;
use super::{
    BurnRemark, CLAIM_CHAIN_DISCRIMINANT, ClaimRequest, Entitlement, FreezeAnchor,
    FrozenRecipients, Lookup, Row, ServiceError, Sora2TxHash, Table,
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

/// The operator's current reservation record for this exact normalized hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reservation {
    /// Neither previously reserved nor currently held.
    Free,
    /// Outstanding, ambiguous, or not reconciled.
    Held,
    /// Independently reconciled release of a historical hold. The digest
    /// identifies the operator's authenticated release evidence.
    Released(Digest),
}

/// An actual execution outcome from the verified Minamoto prefix after H.
/// The signed transaction is rechecked locally, including the issuer,
/// exact instruction, network, metadata, amount and signed expiry.
#[derive(Clone, Debug)]
pub struct MintReceipt {
    /// Certified Minamoto block height.
    pub height: u64,
    /// Original executed transaction including its authorization proof.
    pub transaction: SignedTransaction,
    /// Certified execution status of this transaction.
    pub applied: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::ExecutionV1")]
struct Execution {
    height: u64,
    applied: bool,
}

/// Exhaustive evidence for one SORA 2 hash in a verified pair of prefixes.
pub struct HistoryView {
    /// The two authenticated tips.
    pub heads: FinalizedHeads,
    /// Every burn for this hash strictly after the frozen SORA 2 block.
    pub subsequent_burns: Vec<BurnRemark>,
    /// All claim outcomes for this hash strictly after H, including rejections.
    pub receipts: Vec<MintReceipt>,
    /// The issuing application's imported hold status, excluding this journal.
    pub reservation: Reservation,
}

/// Trusted boundary to the operator's authenticated history readers. Implementors
/// must check finality, network, descent from both pinned heads and completeness
/// through current certified tips. An issuer signature alone proves none of these.
/// The reader also authenticates each release for this hash, including
/// absence of a pending or completed payment in the operator database and
/// archived predecessor histories. Honor every authenticated recovery hold
/// until its operator-approved recipient evidence is verified. Never infer a
/// release from missing history. Refuse incomplete reads, uncertain and
/// unreadable hashes (even for other rows) and stale service snapshots.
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
    held: bool,
    signed: Vec<u8>,
    outcomes: BTreeMap<Digest, Execution>,
    release: Option<Digest>,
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
            Reservation::Held => {
                self.held = true;
                Ok(true)
            }
            Reservation::Free => Ok(frozen_hold || self.held || self.release.is_some()),
            Reservation::Released(proof) => {
                // A release must be stable across retries. If a new hold
                // intervenes, the previous release cannot clear it.
                if proof == [0; 32] || self.release.is_some_and(|old| (old == proof) == self.held) {
                    return Err(ServiceError::Evidence);
                }
                self.held = false;
                self.release = Some(proof);
                Ok(false)
            }
        }
    }
}

/// A single local issuer. Every operation locks the stable lock file and
/// reloads the last complete journal, including when another process issued.
pub struct ClaimService {
    directory: PathBuf,
    frozen: FrozenRecipients,
    definition: AssetDefinitionId,
    issuer: AccountId,
}

impl ClaimService {
    /// Provision once in a **new** directory. A missing journal in an existing
    /// directory must be recovered from durable custody, never reinitialized.
    /// The operator must authenticate the digest and XOR definition against
    /// the adopted checkpoint and the issuer against the issuance policy.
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
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(directory)?;
        let lock = custody::create(&directory.join("issuer.lock"))?;
        lock.lock()?;
        lock.sync_all()?;
        custody::check_size::<Table>(frozen.as_bytes().len() as u64)?;
        let mut inventory = custody::create(&directory.join("recipients.nrt"))?;
        inventory.write_all(frozen.as_bytes())?;
        inventory.sync_all()?;
        let directory = fs::canonicalize(directory)?;
        let service = Self {
            directory,
            frozen,
            definition,
            issuer,
        };
        service.persist(&journal)?;
        let parent = service.directory.parent().ok_or(ServiceError::Journal)?;
        File::open(parent)?.sync_all()?;
        Ok(service)
    }

    /// Restart with the externally pinned approval, XOR definition and issuer.
    ///
    /// # Errors
    /// Rejects missing or corrupt state and changed issuance context.
    pub fn open(
        directory: &Path,
        approved_digest: Digest,
        definition: AssetDefinitionId,
        issuer: AccountId,
    ) -> Result<Self, ServiceError> {
        let directory = fs::canonicalize(directory)?;
        let bytes = custody::read_frame::<Table>(&directory.join("recipients.nrt"))?;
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
        let lock = custody::open(&self.directory.join("issuer.lock"), true)?;
        lock.lock()?;
        let bytes = custody::read_frame::<Journal>(&self.directory.join("journal.nrt"))?;
        let journal: Journal = norito::decode_canonical(&bytes)?;
        if journal.approval != self.frozen.digest()
            || journal.definition != self.definition
            || journal.issuer != self.issuer
        {
            return Err(ServiceError::Journal);
        }
        Ok((lock, journal))
    }

    // Before rename the old journal is authoritative. After rename no bytes
    // leave the process until directory sync succeeds. Readers also complete
    // the sync on retry, including after an uncertain previous sync.
    fn persist(&self, journal: &Journal) -> Result<(), ServiceError> {
        let bytes = norito::encode_canonical(journal)?;
        custody::check_size::<Journal>(bytes.len() as u64)?;
        let next = self.directory.join("journal.next");
        if next.try_exists()? {
            fs::remove_file(&next)?;
        }
        let mut file = custody::create(&next)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(next, self.directory.join("journal.nrt"))?;
        File::open(&self.directory)?.sync_all()?;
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
    /// A wall-clock timeout or an unavailable endpoint never unlocks a hash.
    ///
    /// # Errors
    /// Refuses invalid history, conflicting mints, invalid signatures,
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
        let (_lock, mut state) = self.load()?;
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
            self.persist(&state)?;
        }
        let (lookup, later_burn) = self.resolve(hash, &view)?;
        if let Some(previous) = state.records.get(&key)
            && previous.later_burn != later_burn
        {
            return Err(ServiceError::Evidence);
        }
        let payment = match lookup {
            Lookup::Consumed if !view.receipts.iter().any(|receipt| receipt.applied) => {
                return Ok(Outcome::Paid);
            }
            Lookup::Consumed => return Err(ServiceError::Evidence),
            Lookup::Missing => return Ok(Outcome::Missing),
            Lookup::Review => return Ok(Outcome::Review),
            Lookup::Resolved(payment) => payment,
        };
        if request.stated_recipient.is_some_and(|literal| {
            literal != payment.literal
                && literal != payment.recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT)
        }) || payment.amount.as_quantity().is_zero()
        {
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
            self.persist(&state)?;
            return Ok(Outcome::Paid);
        }
        let frozen_hold = self.frozen.table.reserved.binary_search(&key).is_ok();
        if entry.is_held(view.reservation, frozen_hold)? {
            self.persist(&state)?;
            return Ok(Outcome::Held);
        }
        if !entry.signed.is_empty() {
            let tx: SignedTransaction = norito::decode_canonical(&entry.signed)?;
            let (tx_id, expiry) = self.check_tx(&tx, &payment, &destination)?;
            match seen.get(&tx_id) {
                None if view.heads.minamoto.saturating_add(1) >= expiry => {
                    // Core refuses every transaction at or after its signed
                    // expiry height. This prefix contains every outcome up to
                    // the latest block in which the mint could ever execute.
                    entry.signed.clear();
                }
                None => {
                    let bytes = entry.signed.clone();
                    self.persist(&state)?;
                    return Ok(Outcome::Submit(bytes));
                }
                // An applied mint returned above. The same canonical
                // intent can only reach this branch on a certified rejection.
                Some(_) => entry.signed.clear(),
            }
        }
        self.persist(&state)?;
        let tx = sign(&payment)?;
        let (tx_id, expiry) = self.check_tx(&tx, &payment, &destination)?;
        if seen.contains_key(&tx_id) || expiry <= view.heads.minamoto.saturating_add(1) {
            return Err(ServiceError::Transaction);
        }
        let bytes = norito::encode_canonical(&tx)?;
        state
            .records
            .get_mut(&key)
            .ok_or(ServiceError::Journal)?
            .signed
            .clone_from(&bytes);
        self.persist(&state)?;
        Ok(Outcome::Submit(bytes))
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
            let (id, expiry) = self
                .check_tx(&receipt.transaction, payment, destination)
                .map_err(|_| ServiceError::Evidence)?;
            let result = Execution {
                height: receipt.height,
                applied: receipt.applied,
            };
            if receipt.height <= self.frozen.anchor().checkpoint
                || receipt.height > view.heads.minamoto
                || seen.insert(id, result).is_some()
                || (receipt.applied && (paid || receipt.height >= expiry))
            {
                return Err(ServiceError::Evidence);
            }
            paid |= receipt.applied;
        }
        Ok(seen)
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
        if burn.version != 2 {
            return Ok((Lookup::Review, None));
        }
        let current = Row {
            hash: *hash.as_bytes(),
            index: burn.burn_index,
            block: burn.sora2_block,
            version: burn.version,
            amount: burn.amount.clone(),
            literal: burn.recipient.to_string(),
            destination: Some(burn.recipient.to_string()),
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

    fn check_tx(
        &self,
        tx: &SignedTransaction,
        payment: &Entitlement,
        destination: &AssetId,
    ) -> Result<(Digest, u64), ServiceError> {
        let Executable::Instructions(instructions) = tx.instructions() else {
            return Err(ServiceError::Transaction);
        };
        let [instruction] = instructions.as_ref() else {
            return Err(ServiceError::Transaction);
        };
        let Some(MintBox::Asset(mint)) = instruction.as_any().downcast_ref::<MintBox>() else {
            return Err(ServiceError::Transaction);
        };
        let text =
            |name: &str| norito::json::from_str::<String>(tx.metadata().get(name)?.get()).ok();
        if tx.network_id().map(|id| *id.as_bytes()) != Some(self.frozen.anchor().network)
            || tx.authority() != &self.issuer
            || mint.destination() != destination
            || mint.object() != payment.amount.as_quantity()
            || text("sora_v2_claim_tx_hash") != Some(payment.hash.to_hex())
            || text("sora_nexus_claim_recipient")
                != Some(payment.recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT))
            || tx.verify_signature().is_err()
        {
            return Err(ServiceError::Transaction);
        }
        let expiry = tx.expires_at_height()?.ok_or(ServiceError::Transaction)?;
        Ok((*tx.try_hash_as_entrypoint()?.as_ref(), expiry))
    }
}
