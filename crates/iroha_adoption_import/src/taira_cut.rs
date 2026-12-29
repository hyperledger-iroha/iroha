//! What the four Taira validators sign for the change of release, and what the run reports.
//!
//! Choices come before the run, facts after it. Operation 2 holds the choices: the last old
//! block A, the converted State at A, the release and the two transactions of the first new
//! blocks. The run follows them without another question. Operation 4 holds the facts of that
//! run: the blocks A+1 and A+2 and the snapshot at A+1. Its statement has its own type in the
//! data model, because every node verifies it.
//!
//! The order is operation 1, 3, 2, a trial without signatures, the run, 4. The objects enforce
//! it: the choices name the digest of operation 1 and of the contract table that operation 3
//! fills, and the facts name the digest of the signed choices.
//!
//! This module builds and checks these objects. It holds no key and signs nothing.

use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    block::SignedBlock,
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaSourceAnchorV1,
            migration::{
                FOUNDATION_BLOCK, FOUNDATION_HEIGHT, TairaMigrationEvidenceV1, TairaMigrationPlanV1,
            },
        },
    },
    transaction::TransactionEntrypoint,
};
use sha2::{Digest, Sha256};
use std::marker::PhantomData;
use thiserror::Error;

use replaced::{Earlier, Programs};
pub use text::{readable_address, readable_name, statement_lines};

/// The lanes that continue after the cut.
pub mod lanes;
/// The descriptor of the approved release.
pub mod release;
/// Choices that replace earlier choices for the same last old block.
pub mod replaced;
/// The two approvals beside the cut: the change of the runtime, and a later release.
pub mod requests;
mod text;
/// The two transactions of the first two new blocks.
#[cfg(feature = "native-successor")]
pub mod transactions;

/// Separates the signature over the choices from every other signature of a validator.
pub const CHOICES_DOMAIN: &[u8] = b"iroha:taira:commission-release-and-transition:v1\0";
/// The signed choices in a seat's private folder.
pub const CHOICES_FILE: &str = "authorization.norito";
/// The unsigned report of the run in a seat's private folder.
pub const FACTS_FILE: &str = "run-facts.norito";
/// The two signed transactions, for A+1 and A+2, in their exact wire bytes.
pub const TRANSACTION_FILES: [&str; 2] = ["cut-transaction-1.bin", "cut-transaction-2.bin"];

/// The longest file that a seat reads: a request, or the signed choices.
const CHOICES_LIMIT: usize = 16 << 20;
/// The longest message of operation 2, with its domain. The signed file holds the same choices
/// and four signatures, so this leaves room for them.
const MESSAGE_LIMIT: usize = CHOICES_LIMIT - 4096;
const FACTS_LIMIT: usize = 4096;

/// Whether a terminal shows this character as itself: printable ASCII, or a letter of the
/// account addresses, which also use Japanese syllables. [`readable_name`] and
/// [`readable_address`] write every other sign as its number, because one that hides, or that
/// changes the writing direction, could change how a line reads.
const fn plain(sign: char) -> bool {
    matches!(sign, ' '..='~' | '\u{ff66}'..='\u{ff9f}' | '\u{30f0}' | '\u{30f1}')
}

/// The number of the original network in its account addresses, which begin with `test`.
pub const ADDRESS_PREFIX: u16 = 369;

/// Shows that this thread reads and writes account IDs in the form of the original network.
///
/// The text of an ID begins with a mark of its network, and the thread decides which one. A
/// program starts with the mark `sora` of another network. With that mark every State of the
/// original network is refused, and a printed ID has the wrong form. So a function that opens
/// or compares a State asks for this value: a caller that forgot it does not compile.
#[must_use = "the form ends when this value is dropped"]
#[derive(Debug)]
pub struct OriginalAddresses {
    _form: ChainDiscriminantGuard,
    // The form belongs to the thread, so the value must not move to another one.
    _thread: PhantomData<*const ()>,
}

impl OriginalAddresses {
    /// Use the form of the original network on this thread until the value is dropped.
    pub fn enter() -> Self {
        Self {
            _form: ChainDiscriminantGuard::enter(ADDRESS_PREFIX),
            _thread: PhantomData,
        }
    }
}

/// Why a signed object or a report of the run is refused. No text repeats a file or a key.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CutError {
    /// One rule is broken.
    #[error("{0}")]
    Refused(&'static str),
    /// One row of the lane table is wrong.
    #[error("lane {lane} incarnation {incarnation}: {reason}")]
    Lane {
        /// Number of the lane.
        lane: u32,
        /// Its incarnation in lowercase hexadecimal.
        incarnation: String,
        /// The broken rule.
        reason: &'static str,
    },
}

impl CutError {
    /// The constant part of the text, for a program that prints no value of a file.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Refused(reason) | Self::Lane { reason, .. } => *reason,
        }
    }
}

fn refuse<T>(reason: &'static str) -> Result<T, CutError> {
    Err(CutError::Refused(reason))
}

fn encode<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>, CutError> {
    norito::encode_canonical(value).map_err(|_| CutError::Refused("the object cannot be encoded"))
}

fn decode<T>(bytes: &[u8]) -> Result<T, CutError>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let value: T =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| CutError::Refused("the object is malformed or of another type"))?;
    if encode(&value)? != bytes {
        return refuse("the object is not in its canonical form");
    }
    Ok(value)
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Require that one new block carries the chosen transaction and nothing else.
///
/// The votes do not show this: any valid transaction makes an ordinary block. `carried` are
/// the external entries of the block. `chosen` is the SHA-256 of the exact V1 wire, as
/// [`Choices::transactions`] names it.
///
/// # Errors
/// Refuses an empty block, a second entry, an entry of another kind and another transaction.
pub fn carries_only(carried: &[TransactionEntrypoint], chosen: &[u8; 32]) -> Result<(), CutError> {
    carries_one_of(carried, std::slice::from_ref(chosen))?;
    Ok(())
}

/// [`carries_only`] with every transaction that may stand in the block. Returns the one that does.
fn carries_one_of(
    carried: &[TransactionEntrypoint],
    allowed: &[[u8; 32]],
) -> Result<[u8; 32], CutError> {
    let [TransactionEntrypoint::External(only)] = carried else {
        return refuse("a new block does not carry exactly one signed transaction");
    };
    let wire = only
        .encode_wire_v1()
        .map_err(|_| CutError::Refused("the object cannot be encoded"))?;
    let found = sha(&wire);
    if !allowed.contains(&found) {
        return refuse("a new block carries another transaction than the signed choices");
    }
    Ok(found)
}

/// The same for a complete block and every transaction that may stand in it. Returns the one
/// that does. The block must not merge a lane either.
///
/// A merge whose transactions were all left out adds no entry to the block, so the entries
/// alone do not show it.
///
/// # Errors
/// Refuses a lane merge and everything that [`carries_only`] refuses.
pub fn block_carries_one_of(
    block: &SignedBlock,
    allowed: &[[u8; 32]],
) -> Result<[u8; 32], CutError> {
    if block.lane_merge().is_some() {
        return refuse("a new block also merges a lane, and the signed choices name none");
    }
    carries_one_of(block.external_entrypoints_slice(), allowed)
}

/// The transactions that may stand in A+1 and in A+2. Only a checked chain gives this value.
///
/// New choices may always name new transactions, whatever the seats hold already. All four
/// validators signed every link of the chain. So a block that has a certificate is finished,
/// also if only an earlier link names its transaction. Without a certificate only the present
/// choices count. That is a rule of the executor in the run, and this value does not know it:
/// whoever takes a transaction of [`Self::earlier`] must hold the certificate of the block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedTransactions {
    /// Height of A.
    archived: u64,
    present: [[u8; 32]; 2],
    earlier: Vec<[[u8; 32]; 2]>,
}

impl AllowedTransactions {
    /// Check the chain and take the transactions from it. `programs` are those of `choices`, and
    /// `earlier` are the links that these choices replace.
    ///
    /// # Errors
    /// Refuses choices that are not the next link, see [`Earlier::admit`].
    pub fn of(
        choices: &Choices,
        programs: Programs<'_>,
        earlier: &Earlier,
    ) -> Result<Self, CutError> {
        earlier.admit(choices, programs)?;
        let links = earlier.links().iter();
        Ok(Self {
            archived: choices.source.height,
            present: choices.transactions,
            earlier: links
                .map(|link| link.signed().choices().transactions)
                .collect(),
        })
    }

    /// The transactions of the present choices, for A+1 and for A+2.
    #[must_use]
    pub const fn present(&self) -> [[u8; 32]; 2] {
        self.present
    }

    /// The same pair of every earlier link, from the first to the last.
    #[must_use]
    pub fn earlier(&self) -> &[[[u8; 32]; 2]] {
        &self.earlier
    }

    /// Every transaction that may stand in the block at this height: the present one first, then
    /// the different ones of the earlier links. None if the height is not A+1 or A+2.
    #[must_use]
    pub fn at(&self, height: u64) -> Vec<NamedTransaction> {
        let reached = |above: &u64| self.archived.checked_add(*above) == Some(height);
        let Some(place) = [1, 2].iter().position(reached) else {
            return Vec::new();
        };
        let block = ["A+1", "A+2"][place];
        let mut found = vec![NamedTransaction {
            block,
            sha256: self.present[place],
            replaced: None,
        }];
        for (link, pair) in (1..).zip(&self.earlier) {
            let sha256 = pair[place];
            if found.iter().all(|known| known.sha256 != sha256) {
                found.push(NamedTransaction {
                    block,
                    sha256,
                    replaced: Some(link),
                });
            }
        }
        found
    }

    /// The transactions of the earlier links that the present choices do not name for the same
    /// block any more, first those for A+1.
    #[must_use]
    pub fn replaced(&self) -> Vec<NamedTransaction> {
        let both = [1, 2].map(|above| self.at(self.archived.saturating_add(above)));
        let all = both.into_iter().flatten();
        all.filter(|one| one.replaced.is_some()).collect()
    }

    /// Require that this final block carries exactly one transaction, and one that may stand at
    /// its height. Returns which one.
    ///
    /// The caller has verified the certificate of the block.
    ///
    /// # Errors
    /// Refuses a block at another height than A+1 and A+2, and everything that
    /// [`block_carries_one_of`] refuses.
    pub fn carried_by(&self, block: &SignedBlock) -> Result<NamedTransaction, CutError> {
        let allowed = self.at(block.header().height().get());
        if allowed.is_empty() {
            return refuse(
                "a block is neither A+1 nor A+2, so the signed choices name nothing for it",
            );
        }
        let digests: Vec<_> = allowed.iter().map(|one| one.sha256).collect();
        let found = block_carries_one_of(block, &digests)?;
        allowed
            .into_iter()
            .find(|one| one.sha256 == found)
            .ok_or(CutError::Refused(
                "a new block carries another transaction than the signed choices",
            ))
    }
}

/// A transaction that may stand in one of the two new blocks, and who named it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedTransaction {
    /// `A+1` or `A+2`.
    pub block: &'static str,
    /// SHA-256 of the exact V1 wire, as [`Choices::transactions`] names it.
    pub sha256: [u8; 32],
    /// The number of the first earlier link that named it, counted from 1. `None` if the present
    /// choices name it.
    pub replaced: Option<usize>,
}

impl NamedTransaction {
    /// Which transaction stands in a final block, in plain words.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("{} carries the transaction", self.block),
            format!("  {}", hex::encode(self.sha256)),
        ];
        match self.replaced {
            None => lines.push("  The present choices name it.".to_owned()),
            Some(link) => lines.extend([
                format!("  Number {link} of the chain of choices named it. Later choices replaced them, but"),
                "  the four validators signed them too, and a certified old block is finished.".to_owned(),
            ]),
        }
        lines
    }
}

/// The last old block A of the original network and everything that its proof commits to.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCommissionSourceV1")]
pub struct SourceCut {
    /// The original network.
    pub network: [u8; 32],
    /// Height of the ratified foundation.
    pub foundation_height: u64,
    /// Block of the ratified foundation.
    pub foundation_block: [u8; 32],
    /// Height of A.
    pub height: u64,
    /// Hash of A.
    pub block: [u8; 32],
    /// Certified execution result of A.
    pub result: [u8; 32],
    /// Consensus hash of A.
    pub consensus: [u8; 32],
    /// Certified World root of A in the old encoding.
    pub execution_world: [u8; 32],
    /// Certified State root of A in the old encoding.
    pub post_state: [u8; 32],
    /// SHA-256 of the old snapshot at A.
    pub snapshot_sha256: [u8; 32],
    /// SHA-256 of the consensus records that the old release holds before A+1.
    pub npos_sha256: [u8; 32],
    /// The four commitments over the retained transaction history.
    pub history: [[u8; 32]; 4],
    /// The four validators that finalized A, in the order of their signatures.
    pub committee: [PublicKey; 4],
}

impl SourceCut {
    /// Take the cut from this seat's own authenticated walk through the archive.
    ///
    /// # Errors
    /// Refuses another network, a cut at or below the foundation, another consensus mode, a
    /// committee that is not four BLS-normal keys, and missing local inputs.
    pub fn from_anchor(
        anchor: &TairaSourceAnchorV1,
        history: [[u8; 32]; 4],
        snapshot_sha256: [u8; 32],
        npos: &[u8],
    ) -> Result<Self, CutError> {
        let schedule = &anchor.commitment().schedule;
        if anchor.network_id().as_bytes() != &TAIRA_NETWORK_ID_V1
            || anchor.genesis_hash() != anchor.network_id().into_genesis_hash()
            || anchor.committee().len() != 4
            || schedule.current.mode != ConsensusMode::Npos
            || schedule
                .boundary
                .as_ref()
                .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
            || snapshot_sha256 == [0; 32]
            || npos.is_empty()
        {
            return refuse("expected the original NPoS chain and independently pinned donor");
        }
        let cut = Self {
            network: TAIRA_NETWORK_ID_V1,
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: FOUNDATION_BLOCK,
            height: anchor.height(),
            block: Hash::from(anchor.block_hash()).into(),
            result: anchor.result(),
            consensus: anchor.core_hash(),
            execution_world: anchor.world_state_root().0,
            post_state: anchor.post_state_root().into(),
            snapshot_sha256,
            npos_sha256: sha(npos),
            history,
            committee: std::array::from_fn(|i| {
                anchor.committee()[i].validator.public_key().clone()
            }),
        };
        cut.check()?;
        Ok(cut)
    }

    /// Require the original network, its foundation, a later height and four validators.
    ///
    /// # Errors
    /// Refuses every other cut.
    pub fn check(&self) -> Result<(), CutError> {
        if self.network != TAIRA_NETWORK_ID_V1
            || self.foundation_height != FOUNDATION_HEIGHT
            || self.foundation_block != FOUNDATION_BLOCK
            || self.height <= FOUNDATION_HEIGHT
            || self.height.checked_add(2).is_none()
        {
            return refuse("the source names another network, foundation or height");
        }
        check_committee(&self.committee)
    }

    /// Read a stored cut.
    ///
    /// # Errors
    /// Refuses noncanonical bytes and every cut that [`Self::check`] refuses.
    pub fn open(bytes: &[u8]) -> Result<Self, CutError> {
        let cut: Self = decode(bytes)?;
        cut.check()?;
        Ok(cut)
    }
}

/// Require four different BLS-normal validator keys.
///
/// # Errors
/// Refuses another kind of key and a repeated one.
pub fn check_committee(keys: &[PublicKey; 4]) -> Result<(), CutError> {
    for (index, key) in keys.iter().enumerate() {
        if key.try_algorithm().ok() != Some(Algorithm::BlsNormal) || keys[..index].contains(key) {
            return refuse("invalid Taira release approval roster");
        }
    }
    Ok(())
}

/// Require one valid signature of every validator, in committee order.
///
/// # Errors
/// Refuses a missing, foreign or misplaced signature.
pub fn approved_by(
    committee: &[PublicKey; 4],
    message: &[u8],
    signatures: &[Signature; 4],
) -> Result<(), CutError> {
    for (key, signature) in committee.iter().zip(signatures) {
        signature
            .verify(key, message)
            .map_err(|_| CutError::Refused("release approval missing, invalid or out of order"))?;
    }
    Ok(())
}

/// What the conversion at A carries over. Every seat computes these values from its own files.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaCarriedStateV1")]
pub struct CarriedState {
    /// SHA-256 of the old snapshot at A.
    pub source_snapshot: [u8; 32],
    /// SHA-256 of the complete converted State at A, with the new runtime and operation 1.
    pub converted_state: [u8; 32],
    /// Root of the converted State, as `convert-state` wrote it. A+1 must name it as its parent
    /// root.
    pub published_source: [u8; 32],
    /// Accounts, controllers, aliases, asset definitions and balances of the converted State.
    /// The importer compared each of these rows with the old State, and each supply with the
    /// sum of its balances.
    pub monetary_rows: [u8; 32],
    /// Original replay membership.
    pub external_index: [u8; 32],
    /// Original signed transactions, positions, outcomes and receipts.
    pub external_receipts: [u8; 32],
    /// Historical commitments including anonymous ballot leaves.
    pub all_index: [u8; 32],
    /// Original receipts including those leaves.
    pub all_receipts: [u8; 32],
    /// Permissions, roles, stakes and offline ledger of the converted State, and the consensus
    /// records of the archive. The importer compared the permissions, roles and stakes with the
    /// old State row by row, and the offline ledger by its counts and sums.
    pub obligations: [u8; 32],
}

impl CarriedState {
    fn digests(&self) -> [[u8; 32]; 9] {
        [
            self.source_snapshot,
            self.converted_state,
            self.published_source,
            self.monetary_rows,
            self.external_index,
            self.external_receipts,
            self.all_index,
            self.all_receipts,
            self.obligations,
        ]
    }
}

/// Finished multisig proposals whose old names stay reserved after the cut.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaMultisigReservationsV1")]
pub struct ReservationTable {
    /// Number of reserved proposals, never 0. The State holds two rows for each.
    pub count: u32,
    /// Digest of the ordered table. Two separate readers of the old State must agree on it.
    pub sha256: [u8; 32],
}

/// A list that somebody outside can make longer, by its number of rows and its digest.
///
/// Every account of the old network could register triggers and sponsor programs, so the rows
/// themselves do not belong into a signed object: it would become too long to sign. Each program
/// that uses the choices makes the list again from the old State and compares both values. The
/// complete list lies in a file beside the page of operation 2.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaSignedListV1")]
pub struct SignedList {
    /// Number of rows.
    pub count: u32,
    /// SHA-256 of the file: the rows in ascending order, a line feed after each.
    pub sha256: [u8; 32],
}

impl Default for SignedList {
    /// The list without a row.
    fn default() -> Self {
        Self {
            count: 0,
            sha256: sha(&[]),
        }
    }
}

/// Offline money that the owner gives up for the cut, by its exact amount.
/// Working choice, owner decision 21: without a row the cut stops while any is open.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaOfflineRemainderV1")]
pub struct OfflineRemainder {
    /// The registered offline scheme.
    pub scheme: [u8; 32],
    /// Digest of the registered asset scope.
    pub asset: [u8; 32],
    /// What is still loaded, in the smallest unit of the asset. Never 0.
    pub units: u128,
}

/// Operation 2: everything that the four validators choose before the run.
///
/// It holds no digest of a proof file, a block store or a lane frame, because these differ
/// from seat to seat.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCommissionChoicesV1")]
pub struct Choices {
    /// The last old block A. It stays the first field: the seat signer finds the cut there.
    pub source: SourceCut,
    /// The chain identifier, which stays the same.
    pub chain: String,
    /// What the conversion at A carries over.
    pub carried: CarriedState,
    /// SHA-256 of operation 1 with its four signatures.
    pub runtime_certificate_sha256: [u8; 32],
    /// SHA-256 of the release descriptor. It names the node and every other program of the
    /// change.
    pub release_sha256: [u8; 32],
    /// Approved treatment of every stored original contract program.
    pub dispositions_sha256: [u8; 32],
    /// The triggers that a refused contract blocks.
    pub refused_triggers: SignedList,
    /// The sponsor rules that end because an author supplied an image.
    pub stopped_sponsorships: SignedList,
    /// Every lane incarnation that ever existed up to the cut. No row means undecided.
    pub lanes: Vec<lanes::Lane>,
    /// SHA-256 of the canonical encoding of `lanes`.
    pub lanes_sha256: [u8; 32],
    /// Finished multisig proposals that stay reserved.
    pub reservations: ReservationTable,
    /// Offline money that the owner accepted as lost. Usually none.
    pub accepted_offline_remainders: Vec<OfflineRemainder>,
    /// SHA-256 of the signed transactions of A+1 and A+2, in this order.
    pub transactions: [[u8; 32]; 2],
    /// SHA-256 of what people state about the tests of the programs in the descriptor. In the
    /// first choices it is the file that operation 1 names.
    pub evidence: [u8; 32],
    /// SHA-256 of the complete signed choices that these ones replace, for the same A. All zero
    /// in the first ones. [`replaced`] says what may differ, and how the chain is checked.
    pub replaces: [u8; 32],
}

impl Choices {
    /// Check every rule that needs no other file.
    ///
    /// # Errors
    /// Names the first broken rule.
    pub fn check(&self) -> Result<(), CutError> {
        self.source.check()?;
        if self.chain != TAIRA_CHAIN_ID_V1 {
            return refuse("the choices name another chain");
        }
        if self.lanes_sha256 != sha(&lanes::encode(&self.lanes, self.source.height)?) {
            return refuse("the digest of the continuing lanes differs from their rows");
        }
        let carried = &self.carried;
        if carried.source_snapshot != self.source.snapshot_sha256
            || [
                carried.external_index,
                carried.external_receipts,
                carried.all_index,
                carried.all_receipts,
            ] != self.source.history
            || carried.converted_state == carried.source_snapshot
        {
            return refuse("the converted State does not belong to the last old block");
        }
        if self.runtime_certificate_sha256 == [0; 32] {
            return refuse("operation 1 comes first: the choices name no signed runtime change");
        }
        if self.dispositions_sha256 == [0; 32] {
            return refuse("operation 3 comes first: the choices name no contract table");
        }
        if carried.digests().contains(&[0; 32])
            || [self.release_sha256, self.reservations.sha256, self.evidence].contains(&[0; 32])
            || self.reservations.count == 0
        {
            return refuse("the choices are incomplete");
        }
        if self.transactions.contains(&[0; 32]) || self.transactions[0] == self.transactions[1] {
            return refuse("the choices need two different signed transactions");
        }
        let order = |row: &OfflineRemainder| (row.scheme, row.asset);
        let remainders = &self.accepted_offline_remainders;
        if remainders.iter().any(|row| row.units == 0)
            || !remainders.is_sorted_by(|a, b| order(a) < order(b))
        {
            return refuse("the accepted offline money is out of order, repeated or zero");
        }
        let empty = SignedList::default().sha256;
        if [self.refused_triggers, self.stopped_sponsorships]
            .iter()
            .any(|list| (list.count == 0) != (list.sha256 == empty))
        {
            return refuse("the number of triggers or sponsor rules does not fit its digest");
        }
        Ok(())
    }

    /// The exact message for each validator's signing program.
    ///
    /// # Errors
    /// Refuses choices that break a rule of [`Self::check`], and choices that are too long for
    /// the seats to read. Two lists have no limit of their own: a lane needs the permission to
    /// manage lanes, and the owner writes the rows of offline money. Nobody else can reach the
    /// limit.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, CutError> {
        self.check()?;
        let message = norito::encode_canonical_with_prefix(self, CHOICES_DOMAIN)
            .map_err(|_| CutError::Refused("the object cannot be encoded"))?;
        if message.len() > MESSAGE_LIMIT {
            return refuse(
                "the choices are too long for a seat to read: too many lanes or rows of offline \
                 money",
            );
        }
        Ok(message)
    }

    /// Read back a message that [`Self::signing_bytes`] wrote, for the program that signs it.
    ///
    /// # Errors
    /// Refuses another domain, another type, noncanonical bytes and broken rules.
    pub fn from_signing_bytes(message: &[u8]) -> Result<Self, CutError> {
        let frame = Some(message)
            .filter(|message| message.len() <= MESSAGE_LIMIT)
            .and_then(|message| message.strip_prefix(CHOICES_DOMAIN))
            .ok_or(CutError::Refused("the message does not hold the choices"))?;
        let choices: Self = decode(frame)?;
        choices.check()?;
        Ok(choices)
    }

    /// Verify the four signatures over these choices.
    ///
    /// # Errors
    /// Refuses broken rules and a missing, foreign or misplaced signature.
    pub fn verify(&self, signatures: &[Signature; 4]) -> Result<(), CutError> {
        let message = self.signing_bytes()?;
        approved_by(&self.source.committee, &message, signatures)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSignedChoicesV1")]
struct Envelope {
    choices: Choices,
    signatures: [Signature; 4],
}

/// The choices with four valid signatures. No other way leads to a value of this type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedChoices {
    envelope: Envelope,
    sha256: [u8; 32],
}

impl SignedChoices {
    /// Collect the four signatures.
    ///
    /// # Errors
    /// Refuses broken rules and a missing, foreign or misplaced signature.
    pub fn assemble(choices: Choices, signatures: [Signature; 4]) -> Result<Self, CutError> {
        choices.verify(&signatures)?;
        let envelope = Envelope {
            choices,
            signatures,
        };
        let sha256 = sha(&encode(&envelope)?);
        Ok(Self { envelope, sha256 })
    }

    /// Read and verify the file [`CHOICES_FILE`].
    ///
    /// The four keys come from the file itself, so four invented keys pass here. The committee
    /// is pinned outside of this file: the importer compares the complete [`SourceCut`] with
    /// its own walk through the archive, and the seat signer needs its own key in the list. A
    /// program that uses the choices compares [`Choices::source`] with its archive first.
    ///
    /// # Errors
    /// Refuses noncanonical bytes, broken rules and invalid signatures.
    pub fn open(bytes: &[u8]) -> Result<Self, CutError> {
        if bytes.is_empty() || bytes.len() > CHOICES_LIMIT {
            return refuse("the signed choices are missing or too long");
        }
        let envelope: Envelope = decode(bytes)?;
        envelope.choices.verify(&envelope.signatures)?;
        Ok(Self {
            envelope,
            sha256: sha(bytes),
        })
    }

    /// The exact bytes of the file [`CHOICES_FILE`].
    ///
    /// # Errors
    /// Fails only when the encoder fails.
    pub fn to_bytes(&self) -> Result<Vec<u8>, CutError> {
        encode(&self.envelope)
    }

    /// What the four signed.
    #[must_use]
    pub fn choices(&self) -> &Choices {
        &self.envelope.choices
    }

    /// The four signatures in committee order.
    #[must_use]
    pub fn signatures(&self) -> &[Signature; 4] {
        &self.envelope.signatures
    }

    /// SHA-256 of the complete file. The facts of the run name it.
    #[must_use]
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Join the signed choices and the reported facts to the evidence of operation 4.
    ///
    /// The caller has compared the facts with the two certified blocks and the snapshot.
    ///
    /// # Errors
    /// Refuses facts of a run that followed other choices, other heights than A+1 and A+2, and
    /// repeated values.
    pub fn evidence(&self, facts: &RunFacts) -> Result<TairaMigrationEvidenceV1, CutError> {
        facts.check()?;
        let choices = self.choices();
        if facts.choices_sha256 != self.sha256 {
            return refuse("the run followed other choices than the signed ones");
        }
        if facts.first.height.checked_sub(choices.source.height) != Some(1)
            || facts.second.height.checked_sub(choices.source.height) != Some(2)
            || [facts.first.block, facts.second.block].contains(&choices.source.block)
        {
            return refuse("the run reports other blocks than A+1 and A+2");
        }
        self.check_new_state(facts.target_snapshot, facts.published_target)?;
        let block = Hash::from_marked_bytes(facts.second.block)
            .ok_or(CutError::Refused("the run reports an invalid block hash"))?;
        Ok(self.join(
            facts.target_snapshot,
            facts.published_target,
            facts.target_context,
            facts.second.result,
            block,
        ))
    }

    /// A block has run, so the State at A+1 is neither of the two States at A.
    fn check_new_state(&self, snapshot: [u8; 32], root: [u8; 32]) -> Result<(), CutError> {
        let carried = &self.choices().carried;
        if [carried.source_snapshot, carried.converted_state].contains(&snapshot)
            || root == carried.published_source
        {
            return refuse("the run reports no new State at A+1");
        }
        Ok(())
    }

    fn join(
        &self,
        target_snapshot: [u8; 32],
        published_target: [u8; 32],
        target_context: [u8; 32],
        successor_result: [u8; 32],
        successor: Hash,
    ) -> TairaMigrationEvidenceV1 {
        let choices = self.choices();
        let carried = &choices.carried;
        TairaMigrationEvidenceV1 {
            source_snapshot: carried.source_snapshot,
            published_source: carried.published_source,
            monetary_rows: carried.monetary_rows,
            external_index: carried.external_index,
            external_receipts: carried.external_receipts,
            all_index: carried.all_index,
            all_receipts: carried.all_receipts,
            obligations: carried.obligations,
            authorization: self.sha256,
            release: choices.release_sha256,
            target_snapshot,
            published_target,
            target_context,
            successor_block: HashOf::from_untyped_unchecked(successor),
            successor_result,
            reservations_count: choices.reservations.count,
            reservations_sha256: choices.reservations.sha256,
        }
    }

    /// Require that operation 4 repeats exactly what operation 2 fixed.
    ///
    /// The facts in it are A+1, A+2, the snapshot and the context record. Here they only must not be one of the two
    /// States at A. Each seat compares them with its own run, see [`RunFacts::of`].
    ///
    /// # Errors
    /// Refuses a statement about another cut, committee, conversion, release or approval, and
    /// one without a new State at A+1.
    pub fn check_statement(&self, plan: &TairaMigrationPlanV1) -> Result<(), CutError> {
        let source = &self.choices().source;
        let boundary = plan.boundary();
        if boundary.network.as_bytes() != &source.network
            || boundary.foundation_height != source.foundation_height
            || boundary.foundation_block.as_ref() != &source.foundation_block
            || boundary.last_archived != source.height
            || boundary.archived_block.as_ref() != &source.block
            || boundary.archived_result != source.result
            || plan.source_commitments()
                != [source.consensus, source.execution_world, source.post_state]
            || plan.committee() != &source.committee
        {
            return refuse("the statement names another last old block than the signed choices");
        }
        let given = plan.evidence();
        let signed = self.join(
            given.target_snapshot,
            given.published_target,
            given.target_context,
            given.successor_result,
            given.successor_block.into(),
        );
        if *given != signed {
            return refuse("the statement repeats other values than the signed choices");
        }
        self.check_new_state(given.target_snapshot, given.published_target)
    }
}

/// One block that the run made.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaRunBlockV1")]
pub struct RunBlock {
    /// Global height.
    pub height: u64,
    /// Ledger hash of the block.
    pub block: [u8; 32],
    /// Certified execution result.
    pub result: [u8; 32],
}

/// What the run made. Every seat writes this report itself, and all four must be equal byte
/// for byte. It carries no signature. Operation 4 signs its values after each seat compared
/// them with the two certified blocks and its own snapshot.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaRunFactsV1")]
pub struct RunFacts {
    /// SHA-256 of the signed choices that the run followed.
    pub choices_sha256: [u8; 32],
    /// A+1.
    pub first: RunBlock,
    /// A+2. Two seats that hold different blocks here have different facts.
    pub second: RunBlock,
    /// SHA-256 of the snapshot payload at A+1.
    pub target_snapshot: [u8; 32],
    /// Root of the State at A+1, from a second execution. A+2 names it as its parent root.
    pub published_target: [u8; 32],
    /// SHA-256 of `target.context`, the canonical native-context record of A+1. The result of
    /// A+1 fits more than one spelling of it, so the four stores are equal only by this value.
    pub target_context: [u8; 32],
}

impl RunFacts {
    /// The facts that a statement of operation 4 repeats, for the program that signs it.
    #[must_use]
    pub fn of(plan: &TairaMigrationPlanV1) -> Self {
        let (boundary, evidence) = (plan.boundary(), plan.evidence());
        Self {
            choices_sha256: evidence.authorization,
            first: RunBlock {
                height: boundary.last_archived.saturating_add(1),
                block: Hash::from(boundary.current_block).into(),
                result: boundary.current_result,
            },
            second: RunBlock {
                height: boundary.last_archived.saturating_add(2),
                block: Hash::from(evidence.successor_block).into(),
                result: evidence.successor_result,
            },
            target_snapshot: evidence.target_snapshot,
            published_target: evidence.published_target,
            target_context: evidence.target_context,
        }
    }

    /// Check every rule that needs no other file.
    ///
    /// # Errors
    /// Refuses missing values, two heights that do not follow each other and one block twice.
    pub fn check(&self) -> Result<(), CutError> {
        if [
            self.choices_sha256,
            self.first.block,
            self.first.result,
            self.second.block,
            self.second.result,
            self.target_snapshot,
            self.published_target,
            self.target_context,
        ]
        .contains(&[0; 32])
            || self.first.height.checked_add(1) != Some(self.second.height)
            || self.first.block == self.second.block
        {
            return refuse("the facts of the run are incomplete");
        }
        Ok(())
    }

    /// Read the file [`FACTS_FILE`].
    ///
    /// # Errors
    /// Refuses noncanonical bytes and facts that [`Self::check`] refuses.
    pub fn open(bytes: &[u8]) -> Result<Self, CutError> {
        if bytes.is_empty() || bytes.len() > FACTS_LIMIT {
            return refuse("the facts of the run are missing or too long");
        }
        let facts: Self = decode(bytes)?;
        facts.check()?;
        Ok(facts)
    }

    /// The exact bytes of the file [`FACTS_FILE`].
    ///
    /// # Errors
    /// Refuses facts that [`Self::check`] refuses.
    pub fn to_bytes(self) -> Result<Vec<u8>, CutError> {
        self.check()?;
        encode(&self)
    }
}

#[cfg(test)]
mod tests;
