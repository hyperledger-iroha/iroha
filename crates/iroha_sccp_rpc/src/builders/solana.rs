//! Solana evidence builders (`specs/sccp_solana.md` §5.6).
//!
//! A proof shows a finalized block with a transaction that spends the nonce of an event's witness
//! account. The JSON-RPC names the transactions, and the validators' repair ports serve the
//! blocks ([`SolanaBuilder`]). Everything built is untrusted until `iroha_sccp` verifies it.
//!
//! **Evidence.** The locator of a witness names its event and the block of its last spend. The
//! builder reads that block and then its descendants, until the footer of one carries a
//! certificate of a block read before, under a stored and fresh validator set. Solana needs no
//! backfill: the owner of a witness whose last spend is too old spends its nonce again. No step
//! reads the transactions of an account, because anyone can flood them.
//!
//! **Advances.** While the newest stored set signs, the builder hands over to the next epoch as
//! soon as the program has recorded its validators and the recorder has spent its witness.
//! Otherwise it proves a newer finalized block. A handover carries every staked account as the
//! program recorded it. The program keeps the records until the epoch that they describe has
//! ended, so a handover can still be built early in that epoch, while validators serve the block.
//!
//! **Changed keys.** Solana fixes the signers of an epoch when the epoch before begins, and the
//! program records them a little later. A certificate signed by a validator that changed its key in
//! between does not verify under the recorded keys. Real certificates hold little more than the
//! 80 % that they need, so one of the next blocks often comes without that validator. If none
//! does, the builder ranks the validators by the [keys that a relayer
//! noted](SolanaSource::noted_keys) at that moment.
//!
//! **Bootstraps.** An operator saves the [recorded set](epoch_set) of the current epoch, or that
//! of the next one and waits until it has begun.

use std::{
    cell::RefCell,
    collections::{BTreeMap, btree_map::Entry},
    net::Ipv4Addr,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcAdvanceBytesV1, SccpLcBootstrapV1, SccpLcConsensusSetV1},
};
use iroha_sccp::{
    light_client::{
        profile::{SOLANA_MAX_PARENT_LINKS, SOLANA_MAX_VALIDATORS, SolanaChainProfileV1},
        proof::{SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpLcSetDataV1, SccpSourceProofV1},
        solana::{
            SOLANA_ACCOUNT_BYTES, SOLANA_VALIDATOR_BYTES, SolanaBlockProofV1, SolanaCertificateV1,
            SolanaEpochV1, SolanaLcAdvanceV1, SolanaLcBootstrapV1, SolanaSetHandoverV1,
            SolanaSourceProofV1, check_certificate,
        },
    },
    solana_source::{
        SolanaLocatorV1, SolanaRankedCertificateV1, SolanaRecordedSetV1, SolanaShredBlockV1,
        SolanaSourceError, SolanaVoterKeysV1, SolanaVoterV1, SolanaWitnessV1, epoch_address,
        epoch_holder, event_address, possession_in, rank_voters, recorded_set, set_event,
        set_voters, voters_with,
    },
};
use rand::seq::SliceRandom as _;

use super::{
    AdvanceBudgetV1, BuildError, Failures, SourceChainBuilder, SourceEventRefV1, SourceEvidenceV1,
    TairaLightClientView, fit_advance, fresh_with_margin,
};
use crate::{
    SourceSelection,
    solana::{
        Commitment, RepairClient, RepairError, RepairPeer, SolanaAccount, SolanaClient, base58,
    },
};

/// Slots after a block in which the block that carries its certificate is looked for. A leader
/// may leave out its slots, and a proof links at most [`SOLANA_MAX_PARENT_LINKS`] blocks.
const CERTIFICATE_SLOTS: u64 = 96;
/// Slots before the newest finalized one in which an advance looks for a block.
const RECENT_SLOTS: u64 = 64;
/// Blocks that an advance tries, because a block whose leader replaced its parent proves nothing.
/// Only the first block of a leader can be such a one.
const MAX_BLOCK_TRIES: usize = 3;
/// Finalized blocks that an advance leaves above the block it proves, so that one of them can
/// carry the certificate.
const BLOCKS_ABOVE: usize = 4;
/// Bytes read of an event account. The largest event is a transfer with its payload.
const EVENT_ACCOUNT_BYTES: usize = 2_048;
/// Bytes of an event account before the event: its tag and the bridge.
const EVENT_HEAD_BYTES: usize = 8 + 32;
/// Bytes read of an epoch account: its tag and the address of a set account.
const EPOCH_ACCOUNT_BYTES: usize = 8 + 32;
/// Bytes read of a set account: its head and the most records of an epoch.
const SET_ACCOUNT_BYTES: usize = 125 + SOLANA_ACCOUNT_BYTES * SOLANA_MAX_VALIDATORS;
/// Other witnesses of a validator-set event that a handover tries. Anyone can create some.
const MAX_WITNESS_TRIES: usize = 8;
/// Newest transactions of a vote account in which its proof of possession is looked for. An account
/// that takes part in consensus has about twenty a day.
const POSSESSION_TRANSACTIONS: usize = 128;
/// Time after which the list of validators is read again.
const PEERS_VALID_FOR: Duration = Duration::from_mins(10);

/// Solana data an evidence builder reads. [`SolanaBuilder`] serves it from JSON-RPC and repair
/// ports.
pub trait SolanaSource {
    /// The newest finalized slot.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn finalized_slot(&self) -> Result<u64, BuildError>;

    /// The slots from `first` to `last` that hold a block, in order. The newest may not be
    /// finalized yet.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn block_slots(&self, first: u64, last: u64) -> Result<Vec<u64>, BuildError>;

    /// The block of `slot`.
    ///
    /// # Errors
    ///
    /// No validator serves it.
    fn block(&self, slot: u64) -> Result<SolanaShredBlockV1, BuildError>;

    /// The last blockhash before the finalized block of `slot`.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn previous_blockhash(&self, slot: u64) -> Result<[u8; 32], BuildError>;

    /// The finalized accounts at `addresses`, each cut to its first `length` bytes.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn accounts(
        &self,
        addresses: &[[u8; 32]],
        length: usize,
    ) -> Result<Vec<Option<SolanaAccount>>, BuildError>;

    /// The finalized accounts of `program` that hold `length` bytes and start with `head`, with
    /// their addresses.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn program_accounts(
        &self,
        program: &[u8; 32],
        length: usize,
        head: &[u8],
    ) -> Result<Vec<([u8; 32], Vec<u8>)>, BuildError>;

    /// The proof of possession with which the vote account `vote` got `key`, if one of its newest
    /// transactions holds it.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn possession(&self, vote: &[u8; 32], key: &[u8; 48]) -> Result<Option<Vec<u8>>, BuildError>;

    /// The keys of vote accounts when Solana fixed the signers of `epoch`, where they differ from
    /// the recorded ones. The best note comes first: a relayer that read the accounts before that
    /// moment and every change since then knows them exactly. Its others are readings from a little
    /// before and after.
    fn noted_keys(&self, epoch: u64) -> &[Vec<SolanaVoterKeysV1>];
}

// ---------------------------------------------------------------------------------------------
// Finality
// ---------------------------------------------------------------------------------------------

/// A validator set of the light client.
struct StoredSet {
    set: SolanaEpochV1,
    superseded_at_ms: Option<u64>,
}

fn stored_sets(
    profile: &SolanaChainProfileV1,
    sets: Vec<SccpLcConsensusSetV1>,
) -> Result<Vec<StoredSet>, BuildError> {
    sets.into_iter()
        .map(|stored| {
            let malformed = || {
                BuildError::Unavailable(format!(
                    "Solana validator set {} is malformed",
                    stored.set_id
                ))
            };
            let frame = SccpLcSetDataV1::from_frame(&stored.set_bytes).map_err(|_| malformed())?;
            match frame {
                SccpLcSetDataV1::SolanaTestnet(set)
                    if profile.network() == SccpNetworkV1::SolanaTestnet
                        && set.epoch == stored.set_id =>
                {
                    Ok(StoredSet {
                        set,
                        superseded_at_ms: stored.superseded_at_source_ms,
                    })
                }
                _ => Err(malformed()),
            }
        })
        .collect()
}

/// The proof of possession of each vote account and key that was looked for, if it was found.
type FoundProofs = BTreeMap<([u8; 32], [u8; 48]), Option<Vec<u8>>>;

/// Validator sets and which of them may still vouch for a block.
struct Signers<'a> {
    profile: &'a SolanaChainProfileV1,
    sets: &'a [StoredSet],
    usable: &'a dyn Fn(&StoredSet) -> bool,
    /// A proof is looked for once, however many blocks and witnesses are tried.
    proofs: RefCell<FoundProofs>,
}

impl Signers<'_> {
    fn stored(&self, epoch: u64) -> Option<&SolanaEpochV1> {
        let stored = self.sets.iter().find(|stored| stored.set.epoch == epoch)?;
        Some(&stored.set)
    }

    /// The usable set of the epoch of `slot`.
    fn signing_set(&self, slot: u64) -> Result<&SolanaEpochV1, String> {
        let epoch = self
            .profile
            .epoch_of(slot)
            .ok_or_else(|| format!("slot {slot} lies before the first regular Solana epoch"))?;
        let stored = self
            .sets
            .iter()
            .find(|stored| stored.set.epoch == epoch)
            .ok_or_else(|| {
                format!("the light client does not hold the Solana validators of epoch {epoch}")
            })?;
        if !(self.usable)(stored) {
            return Err(format!(
                "the Solana validators of epoch {epoch} are stale or about to be"
            ));
        }
        Ok(&stored.set)
    }

    /// The certificate in the form of the light client, if `voters` signed it under `set`.
    fn resolve(
        &self,
        ranked: &SolanaRankedCertificateV1,
        voters: &[SolanaVoterV1],
        set: &SolanaEpochV1,
    ) -> Result<SolanaCertificateV1, String> {
        let certificate = ranked
            .resolve(voters, set)
            .map_err(|error| error.to_string())?;
        let previous = set
            .epoch
            .checked_sub(1)
            .and_then(|epoch| self.stored(epoch));
        check_certificate(set, previous, &certificate)
            .map_err(|error| format!("the certificate of slot {}: {error}", ranked.slot))?;
        Ok(certificate)
    }

    /// The certificate in the form of the light client, if a usable set signed it.
    fn check(&self, ranked: &SolanaRankedCertificateV1) -> Result<SolanaCertificateV1, String> {
        let set = self.signing_set(ranked.slot)?;
        self.resolve(ranked, &set_voters(set), set)
    }

    /// The first of the `refused` certificates that verifies under noted keys, and its number.
    fn check_noted<S: SolanaSource + ?Sized>(
        &self,
        source: &S,
        refused: &[SolanaRankedCertificateV1],
    ) -> Result<Option<(usize, SolanaCertificateV1)>, BuildError> {
        let mut rankings = BTreeMap::new();
        let mut proofs = self.proofs.borrow_mut();
        let mut failure = None;
        // To look for a proof that the notes lack takes many requests, and anyone can make it take
        // more. So every certificate gets its turn without that first.
        let turns = [false, true]
            .into_iter()
            .flat_map(|search| refused.iter().enumerate().map(move |one| (search, one)));
        for (search, (number, ranked)) in turns {
            let Ok(set) = self.signing_set(ranked.slot) else {
                continue;
            };
            let previous = set
                .epoch
                .checked_sub(1)
                .and_then(|epoch| self.stored(epoch));
            let rankings = match rankings.entry(set.epoch) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(empty) => empty.insert(noted_rankings(source, set)?),
            };
            for voters in rankings {
                let mut lacking = false;
                let ranks = ranked.last.ranks.iter();
                let notarized = ranked.notarize.iter().flat_map(|votes| &votes.ranks);
                for rank in ranks.chain(notarized) {
                    let Some(voter) = voters.get_mut(*rank) else {
                        continue;
                    };
                    if voter.possession.is_some() || holds(set, &voter.key) {
                        continue;
                    }
                    if previous.is_some_and(|previous| holds(previous, &voter.key)) {
                        voter.possession = Some(Vec::new());
                        continue;
                    }
                    if !search {
                        lacking = true;
                        continue;
                    }
                    let proof = match proofs.entry((voter.vote, voter.key)) {
                        Entry::Occupied(known) => known.into_mut(),
                        // One proof that cannot be looked for must not stop the certificates
                        // that do without it.
                        Entry::Vacant(empty) => {
                            empty.insert(source.possession(&voter.vote, &voter.key).unwrap_or_else(
                                |error| {
                                    failure.get_or_insert(error);
                                    None
                                },
                            ))
                        }
                    };
                    voter.possession.clone_from(proof);
                }
                if lacking {
                    continue;
                }
                if let Ok(certificate) = self.resolve(ranked, voters, set) {
                    return Ok(Some((number, certificate)));
                }
            }
        }
        failure.map_or(Ok(None), Err)
    }

    /// Refuse a block of a cluster that restarted since its validators were stored. The validators
    /// then sign another shred version, which no advance can change.
    fn check_version(&self, block: &SolanaShredBlockV1) -> Result<(), BuildError> {
        let epoch = self.profile.epoch_of(block.slot());
        let stored = self
            .sets
            .iter()
            .find(|stored| Some(stored.set.epoch) == epoch);
        match stored.map(|stored| stored.set.shred_version) {
            Some(version) if version != block.shred_version() => {
                Err(BuildError::Inconsistent(format!(
                    "Solana runs with shred version {}, but the light client holds {version}: the \
                     cluster restarted, so Parliament must bootstrap the light client again",
                    block.shred_version()
                )))
            }
            _ => Ok(()),
        }
    }
}

/// Whether a stored set holds `key`.
fn holds(set: &SolanaEpochV1, key: &[u8; 48]) -> bool {
    set.validators
        .chunks_exact(SOLANA_VALIDATOR_BYTES)
        .any(|record| record[..48] == key[..])
}

/// The ranking of `set`'s epoch under each of its [notes](SolanaSource::noted_keys).
fn noted_rankings<S: SolanaSource + ?Sized>(
    source: &S,
    set: &SolanaEpochV1,
) -> Result<Vec<Vec<SolanaVoterV1>>, BuildError> {
    let notes = source.noted_keys(set.epoch);
    if notes.is_empty() {
        return Ok(Vec::new());
    }
    let recorded = recording(source, &set.set_program, set.epoch)?.ok_or_else(|| {
        BuildError::NotServed(format!(
            "the recorded validators of Solana epoch {}",
            set.epoch
        ))
    })?;
    Ok(notes
        .iter()
        .map(|note| rank_voters(&voters_with(&recorded.accounts, note)))
        .collect())
}

/// A block, its descendants up to a certified one, and the certificate of that one.
struct FinalizedBlocks {
    chain: Vec<SolanaShredBlockV1>,
    certificate: SolanaCertificateV1,
}

impl FinalizedBlocks {
    /// The proof of the first block, over its descendants.
    fn first(&self) -> Result<(&SolanaShredBlockV1, SolanaBlockProofV1), SolanaSourceError> {
        let block = &self.chain[0];
        let links = self.chain[1..].iter().rev();
        let proof = block.block_proof(
            self.certificate.clone(),
            links.map(SolanaShredBlockV1::link).collect(),
        )?;
        Ok((block, proof))
    }

    /// The proof of the certified block itself.
    fn certified(&self) -> Result<SolanaBlockProofV1, SolanaSourceError> {
        self.chain[self.chain.len() - 1].block_proof(self.certificate.clone(), Vec::new())
    }
}

fn inconsistent(error: SolanaSourceError) -> BuildError {
    BuildError::Inconsistent(error.to_string())
}

/// Read the block of slot `first` and its descendants until one carries a certificate for a block
/// read before.
fn finalize<S: SolanaSource + ?Sized>(
    source: &S,
    signers: &Signers<'_>,
    first: u64,
) -> Result<FinalizedBlocks, BuildError> {
    let slots = source.block_slots(first, first.saturating_add(CERTIFICATE_SLOTS))?;
    if slots.first() != Some(&first) {
        return Err(BuildError::NotServed(format!(
            "slot {first} holds no Solana block"
        )));
    }
    let mut chain = vec![source.block(first)?];
    let mut failures = Failures::default();
    let mut refused = Vec::new();
    let mut refused_at = Vec::new();
    signers.check_version(&chain[0])?;
    for slot in slots.into_iter().skip(1).take(SOLANA_MAX_PARENT_LINKS + 1) {
        // The certificates of the blocks before may still serve.
        let block = match source.block(slot) {
            Ok(block) => block,
            Err(error) => {
                failures.build(format_args!("the Solana block of slot {slot}"), &error);
                break;
            }
        };
        let tip = &chain[chain.len() - 1];
        if block.parent() != (tip.slot(), tip.block_id()) {
            failures.state(format!(
                "the Solana block of slot {slot} does not follow the one of slot {}",
                tip.slot()
            ));
            break;
        }
        // Validators ignore a footer that they cannot read.
        if let Ok(Some(ranked)) = block.carried_certificate()
            && let Some(at) = chain.iter().position(|block| {
                (block.slot(), block.block_id()) == (ranked.slot, ranked.block_id)
            })
        {
            match signers.check(&ranked) {
                Ok(certificate) => {
                    chain.truncate(at + 1);
                    return Ok(FinalizedBlocks { chain, certificate });
                }
                Err(reason) => {
                    failures.state(reason);
                    refused.push(ranked);
                    refused_at.push(at);
                }
            }
        }
        chain.push(block);
    }
    match signers.check_noted(source, &refused) {
        Ok(Some((number, certificate))) => {
            chain.truncate(refused_at[number] + 1);
            return Ok(FinalizedBlocks { chain, certificate });
        }
        Ok(None) => {}
        Err(error) => failures.build("the noted keys of the validators", &error),
    }
    failures.state(format!(
        "no usable certificate was found for the Solana block of slot {first}"
    ));
    Err(failures.into_error())
}

/// The newest certified block above slot `after`.
fn newest_block<S: SolanaSource + ?Sized>(
    source: &S,
    signers: &Signers<'_>,
    finalized: u64,
    after: Option<u64>,
) -> Result<FinalizedBlocks, BuildError> {
    let lowest = after.map_or(0, |after| after.saturating_add(1));
    let first = finalized.saturating_sub(RECENT_SLOTS).max(lowest);
    let slots = if first > finalized {
        Vec::new()
    } else {
        source.block_slots(first, finalized)?
    };
    let mut failures = Failures::default();
    let newest = slots
        .len()
        .saturating_sub(BLOCKS_ABOVE)
        .max(1)
        .min(slots.len());
    for slot in slots[..newest].iter().rev().take(MAX_BLOCK_TRIES) {
        match finalize(source, signers, *slot) {
            Ok(blocks) if blocks.chain[blocks.chain.len() - 1].replaced_parent() => {
                failures.state(format!(
                    "the leader replaced the parent of the block certified after slot {slot}"
                ));
            }
            other => return other,
        }
    }
    if slots.is_empty() {
        return Err(BuildError::UpToDate(format!(
            "no Solana block from slot {first} to the finalized slot {finalized}"
        )));
    }
    Err(failures.into_error())
}

// ---------------------------------------------------------------------------------------------
// Witnesses
// ---------------------------------------------------------------------------------------------

/// A witness account and its last noted spend.
struct LocatedWitness {
    address: [u8; 32],
    /// The event that it proves, without the preimage of its nonce.
    witness: SolanaWitnessV1,
    locator: SolanaLocatorV1,
}

/// An event as the SCCP program recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedEvent {
    /// The program that owns the record.
    pub program: [u8; 32],
    /// The bridge that the event belongs to, or zeros for a validator set.
    pub bridge: [u8; 32],
    /// Kind and body.
    pub event: Vec<u8>,
}

/// The event that the account at `address` records.
fn recorded_event<S: SolanaSource + ?Sized>(
    source: &S,
    address: &[u8; 32],
) -> Result<Option<RecordedEvent>, BuildError> {
    let account = source
        .accounts(&[*address], EVENT_ACCOUNT_BYTES)?
        .pop()
        .flatten();
    Ok(account.and_then(|SolanaAccount { owner, data }| {
        let (head, event) = data.split_at_checked(EVENT_HEAD_BYTES)?;
        let bridge = head[8..].try_into().ok()?;
        (event_address(&owner, &bridge, event)? == *address).then(|| RecordedEvent {
            program: owner,
            bridge,
            event: event.to_vec(),
        })
    }))
}

/// Read the locator at `address` and the event of its witness.
///
/// Everything comes from accounts of the SCCP program. The transactions that name an account are no
/// help: anyone can name it in any number of them.
fn located<S: SolanaSource + ?Sized>(
    source: &S,
    address: &[u8; 32],
) -> Result<LocatedWitness, BuildError> {
    let account = source
        .accounts(&[*address], SolanaLocatorV1::BYTES)?
        .pop()
        .flatten();
    let read = || -> Result<Option<LocatedWitness>, BuildError> {
        let Some((owner, locator)) = account
            .and_then(|account| Some((account.owner, SolanaLocatorV1::read(&account.data)?)))
        else {
            return Ok(None);
        };
        let Some(recorded) = recorded_event(source, &locator.record)? else {
            return Ok(None);
        };
        let witness = SolanaWitnessV1 {
            program: recorded.program,
            bridge: recorded.bridge,
            event: recorded.event,
            authority: locator.authority,
            nonce_preimage: [0; 32],
        };
        Ok(witness
            .account()
            .filter(|_| owner == recorded.program && witness.locator().as_ref() == Some(address))
            .map(|address| LocatedWitness {
                address,
                witness,
                locator,
            }))
    };
    read()?.ok_or_else(|| {
        BuildError::NotServed(format!(
            "{} is no locator of a Solana witness account",
            base58::encode(address)
        ))
    })
}

/// The event whose witness has the locator at `address`.
///
/// # Errors
///
/// Any source failure, or another account there.
pub fn located_event<S: SolanaSource + ?Sized>(
    source: &S,
    address: &[u8; 32],
) -> Result<RecordedEvent, BuildError> {
    let SolanaWitnessV1 {
        program,
        bridge,
        event,
        ..
    } = located(source, address)?.witness;
    Ok(RecordedEvent {
        program,
        bridge,
        event,
    })
}

impl LocatedWitness {
    /// Prove the event with the last spend.
    fn prove<S: SolanaSource + ?Sized>(
        &self,
        source: &S,
        signers: &Signers<'_>,
    ) -> Result<SolanaSourceProofV1, BuildError> {
        let again = || {
            format!(
                "the Solana witness account {} needs a new finalized transaction that advances its \
                 nonce and notes it",
                base58::encode(&self.address)
            )
        };
        let Some(slot) = self.locator.spent_slot else {
            return Err(BuildError::NotServed(again()));
        };
        let prove = || {
            // The nonce derives from the last blockhash before the block that set it.
            let witness = SolanaWitnessV1 {
                nonce_preimage: source.previous_blockhash(self.locator.origin_slot)?,
                ..self.witness.clone()
            };
            let blocks = finalize(source, signers, slot)?;
            let (block, proof) = blocks.first().map_err(inconsistent)?;
            if block.replaced_parent() {
                return Err(BuildError::NotServed(
                    "the leader replaced the block's parent, so it proves no event".into(),
                ));
            }
            block
                .witness_proof(proof, &witness)
                .map_err(|error| BuildError::NotServed(error.to_string()))
        };
        prove().map_err(|error| {
            let mut failures = Failures::default();
            failures.build(format_args!("the spend in slot {slot}"), &error);
            failures.state(again());
            failures.into_error()
        })
    }
}

/// Build the evidence of the event whose witness has the `locator`, against the light client
/// that `taira` stores, with sets fresh at `now_ms`.
///
/// # Errors
///
/// Any source failure, or a last spend outside the blocks that a fresh stored set finalized.
pub fn build_evidence<S: SolanaSource + ?Sized>(
    source: &S,
    profile: &SolanaChainProfileV1,
    locator: &[u8; 32],
    taira: &dyn TairaLightClientView,
    now_ms: u64,
) -> Result<SourceEvidenceV1, BuildError> {
    let light_client = taira.light_client()?;
    if light_client.params.network != profile.network() {
        return Err(BuildError::Inconsistent(
            "the Solana proof and the light client select different networks".into(),
        ));
    }
    let sets = stored_sets(profile, taira.sets()?)?;
    let last_seen = light_client.head.latest_finalized.source_time_ms;
    let usable = |stored: &StoredSet| {
        let expiry = stored.superseded_at_ms.unwrap_or(last_seen);
        fresh_with_margin(Some(expiry), light_client.params.ws_bound_ms, now_ms)
    };
    let signers = Signers {
        profile,
        sets: &sets,
        usable: &usable,
        proofs: RefCell::default(),
    };
    let proof = located(source, locator)?.prove(source, &signers)?;
    Ok(SourceEvidenceV1 {
        backfills: Vec::new(),
        proof: SccpSourceProofV1::SolanaTestnet(proof)
            .to_bytes()
            .map_err(|error| BuildError::Inconsistent(format!("proof frame: {error}")))?,
    })
}

// ---------------------------------------------------------------------------------------------
// Validator sets
// ---------------------------------------------------------------------------------------------

/// The validators of an epoch as the SCCP program recorded them.
struct Recording {
    /// Kind and body of the event.
    event: Vec<u8>,
    /// The recorder.
    author: [u8; 32],
    /// Records of the vote accounts.
    accounts: Vec<u8>,
}

/// The recorded validators of `epoch`, or `None` if the program has not recorded them.
///
/// Only the program's own copy will do. The RPC lists the stakes of this moment and accounts that
/// Solana did not admit to the epoch, and a validator may have changed its keys since.
fn recording<S: SolanaSource + ?Sized>(
    source: &S,
    program: &[u8; 32],
    epoch: u64,
) -> Result<Option<Recording>, BuildError> {
    let read = |address: [u8; 32], bytes: usize| -> Result<Option<Vec<u8>>, BuildError> {
        Ok(source
            .accounts(&[address], bytes)?
            .pop()
            .flatten()
            .filter(|account| account.owner == *program)
            .map(|account| account.data))
    };
    let named = epoch_address(program, epoch)
        .ok_or_else(|| BuildError::Inconsistent("the SCCP program has no epoch accounts".into()))?;
    let Some(named) = read(named, EPOCH_ACCOUNT_BYTES)? else {
        return Ok(None);
    };
    let held = match epoch_holder(&named) {
        Some(holder) => read(holder, SET_ACCOUNT_BYTES)?,
        None => None,
    };
    let recording = held
        .as_deref()
        .and_then(SolanaRecordedSetV1::read)
        .filter(|set| set.epoch == epoch)
        .and_then(|set| {
            Some(Recording {
                event: set_event(epoch, set.accounts)?,
                author: set.author,
                accounts: set.accounts.to_vec(),
            })
        });
    recording.map(Some).ok_or_else(|| {
        BuildError::NotServed(format!(
            "the validators that the program {} recorded for epoch {epoch}",
            base58::encode(program)
        ))
    })
}

/// The recorded validators of the epoch `ahead` of the current one: 0 for the current epoch, 1 for
/// the next. An operator saves them and [bootstraps](build_bootstrap) the light client during
/// their epoch. `set_program` is the SCCP program that records the sets of later epochs.
///
/// # Errors
///
/// Any source failure, or an epoch that nobody recorded.
pub fn epoch_set<S: SolanaSource + ?Sized>(
    source: &S,
    profile: &SolanaChainProfileV1,
    set_program: [u8; 32],
    ahead: u64,
) -> Result<SolanaEpochV1, BuildError> {
    let slot = source.finalized_slot()?;
    let current = profile.epoch_of(slot).ok_or_else(|| {
        BuildError::NotServed(format!("slot {slot} lies before the first regular epoch"))
    })?;
    let epoch = current
        .checked_add(ahead)
        .ok_or_else(|| BuildError::Inconsistent("Solana epoch overflows".into()))?;
    let recording = recording(source, &set_program, epoch)?.ok_or_else(|| {
        BuildError::NotServed(format!(
            "the validators of Solana epoch {epoch}, which nobody has recorded"
        ))
    })?;
    let slots = source.block_slots(slot.saturating_sub(RECENT_SLOTS), slot)?;
    let newest = slots
        .last()
        .ok_or_else(|| BuildError::NotServed("a recent finalized Solana block".into()))?;
    let version = source.block(*newest)?.shred_version();
    Ok(recorded_set(
        epoch,
        set_program,
        version,
        &recording.accounts,
    ))
}

/// The handover to the validators of the epoch after `set`'s, or `None` if the program has not
/// recorded them.
///
/// Whoever recorded them has a witness at a known address, unless the caller names the `locator` of
/// another one. If that proves nothing, because its owner spends no nonce, the witnesses of others
/// may.
fn handover<S: SolanaSource + ?Sized>(
    source: &S,
    signers: &Signers<'_>,
    set: &SolanaEpochV1,
    locator: Option<&[u8; 32]>,
) -> Result<Option<SolanaSetHandoverV1>, BuildError> {
    let program = set.set_program;
    let next = set
        .epoch
        .checked_add(1)
        .ok_or_else(|| BuildError::Inconsistent("Solana epoch overflows".into()))?;
    let Some(Recording {
        event,
        author,
        accounts,
    }) = recording(source, &program, next)?
    else {
        return Ok(None);
    };
    let locator = locator.copied().or_else(|| {
        SolanaWitnessV1 {
            program,
            bridge: [0; 32],
            event: event.clone(),
            authority: author,
            nonce_preimage: [0; 32],
        }
        .locator()
    });
    let first = locator
        .ok_or_else(|| BuildError::Inconsistent("the recorder can have no witness".into()))?;
    let prove = |locator: &[u8; 32]| {
        let located = located(source, locator)?;
        if located.witness.program != program || located.witness.event != event {
            return Err(BuildError::Inconsistent(format!(
                "the locator belongs to another event than the validators of Solana epoch {next}"
            )));
        }
        located.prove(source, signers)
    };
    let mut failures = Failures::default();
    match prove(&first) {
        Ok(proof) => return Ok(Some(SolanaSetHandoverV1 { proof, accounts })),
        Err(error @ BuildError::Inconsistent(_)) => return Err(error),
        Err(error) => failures.build("the first witness", &error),
    }
    let others = locators_of(source, signers, &program, &event).unwrap_or_else(|error| {
        failures.build("the witnesses of others", &error);
        Vec::new()
    });
    for locator in others
        .iter()
        .filter(|other| **other != first)
        .take(MAX_WITNESS_TRIES)
    {
        match prove(locator) {
            Ok(proof) => return Ok(Some(SolanaSetHandoverV1 { proof, accounts })),
            Err(error) => failures.build(
                format_args!("the witness of {}", base58::encode(locator)),
                &error,
            ),
        }
    }
    Err(failures.into_error())
}

/// The locators of the witnesses of a validator-set event that were spent while a stored set signed,
/// the last spent one first. Later spends prove nothing, and anyone can make many of them.
fn locators_of<S: SolanaSource + ?Sized>(
    source: &S,
    signers: &Signers<'_>,
    program: &[u8; 32],
    event: &[u8],
) -> Result<Vec<[u8; 32]>, BuildError> {
    let record = event_address(program, &[0; 32], event)
        .ok_or_else(|| BuildError::Inconsistent("the event can have no account".into()))?;
    let mut found: Vec<_> = source
        .program_accounts(
            program,
            SolanaLocatorV1::BYTES,
            &SolanaLocatorV1::head(&record),
        )?
        .into_iter()
        .filter_map(|(address, data)| Some((SolanaLocatorV1::read(&data)?.spent_slot?, address)))
        .filter(|(spent, _)| signers.signing_set(*spent).is_ok())
        .collect();
    found.sort_unstable_by(|a, b| b.cmp(a));
    Ok(found.into_iter().map(|(_, address)| address).collect())
}

/// Build the next advance of the light client that `taira` stores: the handover to the next epoch
/// if it is ready, otherwise a newer finalized block. `locator` names the witness of the next
/// validators if it is not their recorder's.
///
/// # Errors
///
/// Any source failure, or a light client that missed a handover.
pub fn build_advance<S: SolanaSource + ?Sized>(
    source: &S,
    profile: &SolanaChainProfileV1,
    taira: &dyn TairaLightClientView,
    budget: AdvanceBudgetV1,
    locator: Option<&[u8; 32]>,
) -> Result<SccpLcAdvanceBytesV1, BuildError> {
    let head = taira.light_client()?.head;
    let sets = stored_sets(profile, taira.sets()?)?;
    let newest = sets
        .iter()
        .find(|stored| stored.set.epoch == head.latest_set_id)
        .ok_or_else(|| {
            BuildError::Unavailable("the newest Solana validator set is not stored".into())
        })?;
    let signers = Signers {
        profile,
        sets: &sets,
        // The verifier decides about freshness: an advance is the way to regain it.
        usable: &|_| true,
        proofs: RefCell::default(),
    };
    let finalized = source.finalized_slot()?;
    let epoch = profile.epoch_of(finalized);
    let frame = |mut items: Vec<SolanaLcAdvanceV1>| {
        SccpLcAdvanceV1::SolanaTestnet(items.pop().expect("one item"))
    };
    let one = AdvanceBudgetV1 {
        max_items: budget.max_items.min(1),
        ..budget
    };
    let mut failures = Failures::default();
    let age = epoch.and_then(|epoch| epoch.checked_sub(newest.set.epoch));
    if matches!(age, Some(0 | 1)) {
        match handover(source, &signers, &newest.set, locator) {
            Ok(Some(handover)) => {
                return fit_advance(vec![SolanaLcAdvanceV1::Handover(handover)], one, frame);
            }
            Ok(None) => failures.state(format!(
                "the validators of Solana epoch {} are not recorded",
                newest.set.epoch.saturating_add(1)
            )),
            Err(error) => failures.build("the next Solana validator set", &error),
        }
    }
    if age > Some(0) {
        failures.state(format!(
            "the Solana light client holds no validators after epoch {}; their epoch has ended, so \
             without that handover only a new bootstrap can continue",
            newest.set.epoch
        ));
        return Err(failures.into_error());
    }
    let after = Some(head.latest_finalized.source_height);
    match newest_block(source, &signers, finalized, after)
        .and_then(|blocks| blocks.certified().map_err(inconsistent))
    {
        Ok(block) => fit_advance(vec![SolanaLcAdvanceV1::Finalized(block)], one, frame),
        Err(error @ BuildError::UpToDate(_)) => Err(error),
        Err(error) => {
            failures.build("a newer Solana block", &error);
            Err(failures.into_error())
        }
    }
}

/// Build the bootstrap of a light client from a trusted `set` and the newest block that it
/// finalized.
///
/// # Errors
///
/// Any source failure, or a set of another epoch than the current one.
pub fn build_bootstrap<S: SolanaSource + ?Sized>(
    source: &S,
    profile: &SolanaChainProfileV1,
    set: &SolanaEpochV1,
) -> Result<SccpLcBootstrapV1, BuildError> {
    let finalized = source.finalized_slot()?;
    let current = profile.epoch_of(finalized);
    if current != Some(set.epoch) {
        return Err(BuildError::Unavailable(format!(
            "the saved Solana validators are those of epoch {}, but slot {finalized} lies in {}",
            set.epoch,
            current.map_or_else(
                || "no regular epoch".to_owned(),
                |epoch| format!("epoch {epoch}")
            )
        )));
    }
    let sets = [StoredSet {
        set: set.clone(),
        superseded_at_ms: None,
    }];
    let signers = Signers {
        profile,
        sets: &sets,
        usable: &|_| true,
        proofs: RefCell::default(),
    };
    let first = profile.first_slot(set.epoch).unwrap_or_default();
    let block = newest_block(source, &signers, finalized, first.checked_sub(1))?
        .certified()
        .map_err(inconsistent)?;
    SccpLcBootstrapDataV1::SolanaTestnet(SolanaLcBootstrapV1 {
        set: set.clone(),
        block,
    })
    .to_bootstrap()
    .map_err(|error| BuildError::Inconsistent(format!("bootstrap frame: {error}")))
}

// ---------------------------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------------------------

/// The Solana evidence builder over public JSON-RPC endpoints and the repair ports of the
/// validators that they name.
#[derive(Debug)]
pub struct SolanaBuilder {
    profile: SolanaChainProfileV1,
    rpc: SolanaClient,
    repair: RepairClient,
    bootstrap_set: Option<SolanaEpochV1>,
    set_locator: Option<[u8; 32]>,
    noted_keys: BTreeMap<u64, Vec<Vec<SolanaVoterKeysV1>>>,
    peers: Mutex<Option<(Instant, Vec<RepairPeer>)>>,
}

impl SolanaBuilder {
    /// A builder of `profile`'s cluster. Its repairs share the time budget of `rpc`.
    ///
    /// # Errors
    ///
    /// No UDP socket.
    pub fn new(profile: SolanaChainProfileV1, rpc: SolanaClient) -> Result<Self, BuildError> {
        let repair = RepairClient::new(rpc.transport().budget().clone())?;
        Ok(Self {
            profile,
            rpc,
            repair,
            bootstrap_set: None,
            set_locator: None,
            noted_keys: BTreeMap::new(),
            peers: Mutex::new(None),
        })
    }

    /// The same builder, which bootstraps light clients from the trusted `set`.
    #[must_use]
    pub fn with_bootstrap_set(mut self, set: SolanaEpochV1) -> Self {
        self.bootstrap_set = Some(set);
        self
    }

    /// The same builder, which hands over to the next validators with the witness at `locator`.
    #[must_use]
    pub const fn with_set_locator(mut self, locator: Option<[u8; 32]>) -> Self {
        self.set_locator = locator;
        self
    }

    /// The same builder with [notes](SolanaSource::noted_keys) for some epochs.
    #[must_use]
    pub fn with_noted_keys(mut self, notes: BTreeMap<u64, Vec<Vec<SolanaVoterKeysV1>>>) -> Self {
        self.noted_keys = notes;
        self
    }

    /// The JSON-RPC client.
    #[must_use]
    pub const fn rpc(&self) -> &SolanaClient {
        &self.rpc
    }

    /// Select the profile that committed Taira state names.
    pub const fn set_profile(&mut self, profile: SolanaChainProfileV1) {
        self.profile = profile;
    }

    /// The event whose witness has the locator at `address` ([`located_event`]).
    ///
    /// # Errors
    ///
    /// See [`located_event`].
    pub fn located_event(&self, address: &[u8; 32]) -> Result<RecordedEvent, BuildError> {
        located_event(self, address)
    }

    /// The recorded validators of the current epoch, or `ahead` epochs later ([`epoch_set`]).
    ///
    /// # Errors
    ///
    /// See [`epoch_set`].
    pub fn epoch_set(
        &self,
        set_program: [u8; 32],
        ahead: u64,
    ) -> Result<SolanaEpochV1, BuildError> {
        epoch_set(self, &self.profile, set_program, ahead)
    }

    /// Validators to ask for blocks, in random order.
    fn peers(&self) -> Result<Vec<RepairPeer>, BuildError> {
        let mut known = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((read_at, peers)) = known.as_ref()
            && read_at.elapsed() < PEERS_VALID_FOR
        {
            return Ok(peers.clone());
        }
        let nodes = self.rpc.repair_peers()?;
        // A remote endpoint must not make this host send packets into its own network.
        let local = self
            .rpc
            .transport()
            .endpoints()
            .preferred_endpoint()
            .is_loopback();
        let mut peers: Vec<_> = nodes
            .into_iter()
            .map(|(peer, _)| peer)
            .filter(|peer| local || is_public(*peer.address.ip()))
            .collect();
        if peers.is_empty() {
            return Err(BuildError::NotServed(
                "the endpoint names no Solana validator that serves repairs".into(),
            ));
        }
        peers.shuffle(&mut rand::rng());
        *known = Some((Instant::now(), peers.clone()));
        Ok(peers)
    }
}

/// Whether `address` belongs to a host on the public internet.
fn is_public(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_documentation()
        || a == 0
        || a >= 240
        // Carrier-grade NAT, protocol assignments and benchmarks.
        || (a == 100 && b & 0xc0 == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && b & 0xfe == 18))
}

impl From<RepairError> for BuildError {
    fn from(error: RepairError) -> Self {
        match error {
            RepairError::Socket(_) | RepairError::OutOfTime => Self::Unavailable(error.to_string()),
            RepairError::NotHeld { .. }
            | RepairError::Incomplete { .. }
            | RepairError::Invalid { .. } => Self::NotServed(error.to_string()),
        }
    }
}

/// One selection per JSON-RPC endpoint.
impl SourceSelection for SolanaBuilder {
    fn selections(&self) -> usize {
        self.rpc.transport().endpoints().selections()
    }

    fn selection(&self) -> usize {
        self.rpc.transport().endpoints().selection()
    }

    fn select(&self, index: usize) {
        self.rpc.transport().endpoints().select(index);
    }
}

impl SolanaSource for SolanaBuilder {
    fn finalized_slot(&self) -> Result<u64, BuildError> {
        let (slot, genesis) = self.rpc.head(Commitment::Finalized)?;
        if genesis != self.profile.genesis_hash {
            return Err(BuildError::Inconsistent(format!(
                "the endpoint serves the Solana cluster {}, not {}",
                base58::encode(&genesis),
                base58::encode(&self.profile.genesis_hash)
            )));
        }
        Ok(slot)
    }

    fn block_slots(&self, first: u64, last: u64) -> Result<Vec<u64>, BuildError> {
        Ok(self.rpc.blocks(first, last, Commitment::Confirmed)?)
    }

    fn block(&self, slot: u64) -> Result<SolanaShredBlockV1, BuildError> {
        Ok(self.repair.block(slot, &self.peers()?)?)
    }

    fn previous_blockhash(&self, slot: u64) -> Result<[u8; 32], BuildError> {
        self.rpc
            .previous_blockhash(slot)?
            .ok_or_else(|| BuildError::NotServed(format!("the Solana block of slot {slot}")))
    }

    fn accounts(
        &self,
        addresses: &[[u8; 32]],
        length: usize,
    ) -> Result<Vec<Option<SolanaAccount>>, BuildError> {
        Ok(self.rpc.accounts(addresses, length)?)
    }

    fn program_accounts(
        &self,
        program: &[u8; 32],
        length: usize,
        head: &[u8],
    ) -> Result<Vec<([u8; 32], Vec<u8>)>, BuildError> {
        Ok(self.rpc.program_accounts(program, length, head)?)
    }

    fn possession(&self, vote: &[u8; 32], key: &[u8; 48]) -> Result<Option<Vec<u8>>, BuildError> {
        let page = self
            .rpc
            .signatures_page(vote, POSSESSION_TRANSACTIONS, None, None)?;
        for found in page.iter().filter(|found| !found.failed) {
            let instructions = self
                .rpc
                .transaction(&found.signature)?
                .and_then(|transaction| transaction.instructions)
                .unwrap_or_default();
            let proof = instructions
                .iter()
                .filter(|instruction| instruction.accounts.contains(vote))
                .find_map(|instruction| possession_in(&instruction.data, vote, key));
            if proof.is_some() {
                return Ok(proof);
            }
        }
        Ok(None)
    }

    fn noted_keys(&self, epoch: u64) -> &[Vec<SolanaVoterKeysV1>] {
        self.noted_keys.get(&epoch).map_or(&[], Vec::as_slice)
    }
}

impl SourceChainBuilder for SolanaBuilder {
    fn network(&self) -> SccpNetworkV1 {
        self.profile.network()
    }

    /// The bootstrap from the saved validator set of the current epoch.
    fn bootstrap(&self) -> Result<SccpLcBootstrapV1, BuildError> {
        let set = self.bootstrap_set.as_ref().ok_or_else(|| {
            BuildError::Unavailable(
                "a Solana bootstrap needs the validators of the current epoch, saved in the epoch \
                 before; no node serves them afterwards"
                    .into(),
            )
        })?;
        build_bootstrap(self, &self.profile, set)
    }

    fn advance(
        &self,
        light_client: &dyn TairaLightClientView,
        budget: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
        build_advance(
            self,
            &self.profile,
            light_client,
            budget,
            self.set_locator.as_ref(),
        )
    }

    fn evidence(
        &self,
        event: &SourceEventRefV1,
        light_client: &dyn TairaLightClientView,
        now_ms: u64,
    ) -> Result<SourceEvidenceV1, BuildError> {
        match event {
            SourceEventRefV1::Solana { locator } => {
                build_evidence(self, &self.profile, locator, light_client, now_ms)
            }
            SourceEventRefV1::Evm { .. } | SourceEventRefV1::Ton { .. } => {
                Err(BuildError::Inconsistent("not a Solana event".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests;
