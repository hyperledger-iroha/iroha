//! Off-chain reading of Solana blocks: proofs for the Solana light client from raw data shreds
//! (`specs/sccp_solana.md` §5.6).
//!
//! Nothing here is trusted. A keeper or wallet gets the shreds of a block from any validator's
//! repair port, and the light client on Taira checks every byte of the result.

use core::{fmt, ops::Range};

use crate::{
    light_client::solana::{
        SOLANA_ACCOUNT_BYTES, SOLANA_VALIDATOR_BYTES, SolanaAggregateV1, SolanaBlockProofV1,
        SolanaCertificateV1, SolanaEpochV1, SolanaExtraSignerV1, SolanaFecSetV1, SolanaFooterV1,
        SolanaParentLinkV1, SolanaShredV1, SolanaSlowVotesV1, SolanaSourceProofV1, SolanaVotesV1,
        UNREADABLE_KEY, holds_key,
    },
    solana_native::{
        DataShred, RESIGNED_BYTES, Reader, SHREDS_PER_SET, SIBLING_BYTES, SIGNED_BYTES,
        find_program_address, footer_time, header_parent, join, nonce_of, parent_leaf,
        program_address, replacement_parent, set_root, shred_leaf, transactions,
    },
    v1::hashes::keccak256,
};

const SET: usize = SHREDS_PER_SET as usize;
/// Bytes of a data shred as validators send it.
pub const SOLANA_DATA_SHRED_BYTES: usize = 1_203;
const SIGNATURE_BYTES: usize = 64;
const PROOF_BYTES: usize = SOLANA_DATA_SHRED_BYTES - SIGNATURE_BYTES - SIGNED_BYTES;

/// Why shreds or a certificate yield no proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaSourceError {
    /// The shreds are not all data shreds of one block in order.
    IncompleteBlock,
    /// The block does not start with a header.
    MissingHeader,
    /// The block has no footer.
    MissingFooter,
    /// No transaction of the block spends the nonce of the witness account.
    MissingWitness,
    /// A certificate names a rank without a validator.
    UnknownRank,
    /// A signer's key is not in the stored set and its proof of possession is not known.
    MissingPossession,
}

impl fmt::Display for SolanaSourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::IncompleteBlock => "the shreds are not one complete Solana block",
            Self::MissingHeader => "the Solana block has no header",
            Self::MissingFooter => "the Solana block has no footer",
            Self::MissingWitness => "no transaction of the block spends the witness nonce",
            Self::UnknownRank => "the certificate names an unknown validator rank",
            Self::MissingPossession => {
                "a signer changed its key and its proof of possession is unknown"
            }
        })
    }
}

impl std::error::Error for SolanaSourceError {}

/// A certificate as a block footer carries it: signers are named by rank.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaRankedCertificateV1 {
    /// Slot of the certified block.
    pub slot: u64,
    /// Its block id.
    pub block_id: [u8; 32],
    /// Finalizations, or the notarizations of a fast certificate.
    pub last: SolanaRankedVotesV1,
    /// Notarizations of a slow certificate.
    pub notarize: Option<SolanaRankedVotesV1>,
}

/// An aggregate signature and the ranks of its signers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaRankedVotesV1 {
    /// 96-byte signature.
    pub signature: Vec<u8>,
    /// Ascending ranks.
    pub ranks: Vec<usize>,
}

impl SolanaRankedVotesV1 {
    fn read(reader: &mut Reader<'_>) -> Option<Self> {
        let signature = reader.take(96)?.to_vec();
        let length = usize::from(reader.u16()?);
        // A version byte, the number of bits, and the bits from the lowest one up.
        let mut bitmap = Reader::new(reader.take(length)?);
        if bitmap.u8()? != 0 {
            return None;
        }
        let bits = usize::from(bitmap.u16()?);
        let bytes = bitmap.take(length - 3)?;
        let ranks = (0..bits)
            .filter(|at| {
                bytes
                    .get(at / 8)
                    .is_some_and(|byte| byte >> (at % 8) & 1 == 1)
            })
            .collect();
        Some(Self { signature, ranks })
    }
}

/// The BLS identity of a vote account during an epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaVoterV1 {
    /// Vote account.
    pub vote: [u8; 32],
    /// Node identity.
    pub node: [u8; 32],
    /// BLS key.
    pub key: [u8; 48],
    /// Stake in the epoch.
    pub stake: u64,
    /// Proof of possession of the key. Only a key that the stored set does not hold needs it. It is
    /// empty for a key that the stored set of the epoch before holds.
    pub possession: Option<Vec<u8>>,
}

/// The keys of a vote account at some moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaVoterKeysV1 {
    /// Vote account.
    pub vote: [u8; 32],
    /// Node identity.
    pub node: [u8; 32],
    /// BLS key, or zeros without one.
    pub key: [u8; 48],
    /// The proof of possession of the key, if whoever noted the key has it.
    pub possession: Option<Vec<u8>>,
}

/// Sort the voters of an epoch as Solana ranks them: without those who share a key or node
/// identity, by falling stake and then by key. Accounts that the SCCP program could not read all
/// stay.
#[must_use]
pub fn rank_voters(voters: &[SolanaVoterV1]) -> Vec<SolanaVoterV1> {
    let once = |voter: &&SolanaVoterV1| {
        let same = |other: &&SolanaVoterV1| other.key == voter.key || other.node == voter.node;
        voter.stake != 0 && (voter.key == UNREADABLE_KEY || voters.iter().filter(same).count() == 1)
    };
    let mut ranked: Vec<_> = voters.iter().filter(once).cloned().collect();
    sort_by_rank(&mut ranked);
    ranked
}

/// The voters that a stored set ranks. It holds neither vote accounts nor node identities, which
/// are zeros here.
///
/// A validator that changed its key between Solana's snapshot for the epoch and the event that
/// recorded the set signs with the old key. A certificate with its signature then does not verify
/// under these voters.
#[must_use]
pub fn set_voters(set: &SolanaEpochV1) -> Vec<SolanaVoterV1> {
    let mut ranked: Vec<_> = set
        .validators
        .chunks_exact(SOLANA_VALIDATOR_BYTES)
        .filter_map(|record| {
            let mut reader = Reader::new(record);
            Some(SolanaVoterV1 {
                vote: [0; 32],
                node: [0; 32],
                key: reader.array()?,
                stake: u64::from_be_bytes(reader.array()?),
                possession: None,
            })
        })
        .collect();
    sort_by_rank(&mut ranked);
    ranked
}

fn sort_by_rank(voters: &mut [SolanaVoterV1]) {
    voters.sort_by(|a, b| b.stake.cmp(&a.stake).then(a.key.cmp(&b.key)));
}

/// The set that a validator-set event with these `accounts` stores for `epoch`.
#[must_use]
pub fn recorded_set(
    epoch: u64,
    set_program: [u8; 32],
    shred_version: u16,
    accounts: &[u8],
) -> SolanaEpochV1 {
    let voters = voters_of(accounts);
    let mut ranked = rank_voters(&voters);
    // The light client keeps the order of the accounts.
    ranked.sort_by_key(|voter| voter.vote);
    SolanaEpochV1 {
        epoch,
        set_program,
        shred_version,
        validators: ranked
            .iter()
            .flat_map(|voter| voter.key.into_iter().chain(voter.stake.to_be_bytes()))
            .collect(),
    }
}

/// Kind byte and body of the validator-set event for `epoch` with these `accounts`. `None` for
/// accounts that no event can hold.
#[must_use]
pub fn set_event(epoch: u64, accounts: &[u8]) -> Option<Vec<u8>> {
    let mut hash = keccak256(&[b"SCCP/SOLANA/SET/V1", &epoch.to_be_bytes()]);
    let mut total = 0_u64;
    let records = accounts.chunks_exact(SOLANA_ACCOUNT_BYTES);
    let count = u32::try_from(records.len()).ok()?;
    for record in records {
        hash = keccak256(&[&hash, record]);
        let stake = u64::from_be_bytes(*record.last_chunk()?);
        total = total.checked_add(stake)?;
    }
    let mut event = vec![6];
    event.extend_from_slice(&epoch.to_be_bytes());
    event.extend_from_slice(&count.to_be_bytes());
    event.extend_from_slice(&total.to_be_bytes());
    event.extend_from_slice(&hash);
    Some(event)
}

/// Address of the account in which `program` records an event of `bridge`, or `None` if the event
/// has no address.
#[must_use]
pub fn event_address(program: &[u8; 32], bridge: &[u8; 32], event: &[u8]) -> Option<[u8; 32]> {
    find_program_address(&[b"event", &event_id(bridge, event)], program).map(|(address, _)| address)
}

/// Address of the account in which `program` names the account with the recorded validators of
/// `epoch`, or `None` if there is none.
#[must_use]
pub fn epoch_address(program: &[u8; 32], epoch: u64) -> Option<[u8; 32]> {
    find_program_address(&[b"epoch", &epoch.to_be_bytes()], program).map(|(address, _)| address)
}

/// The account that an [`epoch_address`] with this `data` names.
#[must_use]
pub fn epoch_holder(data: &[u8]) -> Option<[u8; 32]> {
    data.strip_prefix(b"SCCPepo1")?.try_into().ok()
}

/// The recorded validators in a set account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolanaRecordedSetV1<'a> {
    /// Who recorded them.
    pub author: [u8; 32],
    /// The epoch whose blocks they certify.
    pub epoch: u64,
    /// Records of the vote accounts, for [`recorded_set`] and [`set_event`].
    pub accounts: &'a [u8],
}

impl<'a> SolanaRecordedSetV1<'a> {
    /// Read the content of a set account. `None` for another account or an unrecorded set.
    #[must_use]
    pub fn read(data: &'a [u8]) -> Option<Self> {
        let mut reader = Reader::new(data);
        (reader.take(8)? == b"SCCPset1").then_some(())?;
        let author = reader.array()?;
        let epoch = u64::from_be_bytes(reader.array()?);
        reader.take(32)?; // The last vote account.
        let count = usize::try_from(u32::from_be_bytes(reader.array()?)).ok()?;
        reader.take(8 + 32)?; // Stake and hash.
        (reader.u8()? == 1).then_some(())?;
        // The account can be longer: it held an older set before.
        let accounts = reader.take(count.checked_mul(SOLANA_ACCOUNT_BYTES)?)?;
        Some(Self {
            author,
            epoch,
            accounts,
        })
    }
}

/// Where the SCCP program noted the last spend of a witness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolanaLocatorV1 {
    /// Address of the event account.
    pub record: [u8; 32],
    /// Nonce authority of the witness.
    pub authority: [u8; 32],
    /// Slot of the spend, or `None` before the first one.
    pub spent_slot: Option<u64>,
    /// Slot whose block had set the spent nonce.
    pub origin_slot: u64,
}

impl SolanaLocatorV1 {
    /// Bytes of a locator account.
    pub const BYTES: usize = 8 + 32 + 32 + 3 * 8;
    const TAG: &'static [u8; 8] = b"SCCPloc1";

    /// How every locator of a witness of `record` begins.
    #[must_use]
    pub fn head(record: &[u8; 32]) -> Vec<u8> {
        [&Self::TAG[..], record].concat()
    }

    /// Read the content of a locator account. `None` for another account.
    #[must_use]
    pub fn read(data: &[u8]) -> Option<Self> {
        let mut reader = Reader::new(data);
        (data.len() == Self::BYTES && reader.take(8)? == Self::TAG).then_some(())?;
        let record = reader.array()?;
        let authority = reader.array()?;
        reader.take(8)?; // Where the current nonce was set.
        let spent_slot = u64::from_be_bytes(reader.array()?);
        Some(Self {
            record,
            authority,
            spent_slot: (spent_slot != 0).then_some(spent_slot),
            origin_slot: u64::from_be_bytes(reader.array()?),
        })
    }
}

fn event_id(bridge: &[u8; 32], event: &[u8]) -> [u8; 32] {
    keccak256(&[b"SCCP/SOLANA/EVENT/V1", bridge, event])
}

/// The accounts of a validator-set event as voters. Accounts without a key do not vote.
#[must_use]
pub fn voters_of(accounts: &[u8]) -> Vec<SolanaVoterV1> {
    voters_with(accounts, &[])
}

/// The accounts of a validator-set event as voters, each with its keys in `earlier` if it is there.
///
/// Solana fixes the signers of an epoch when the epoch before begins, and the program records them
/// a little later. This is the signers' true ranking if `earlier` holds the keys of the accounts
/// that changed in between.
#[must_use]
pub fn voters_with(accounts: &[u8], earlier: &[SolanaVoterKeysV1]) -> Vec<SolanaVoterV1> {
    accounts
        .chunks_exact(SOLANA_ACCOUNT_BYTES)
        .filter_map(|record| {
            let mut reader = Reader::new(record);
            let mut voter = SolanaVoterV1 {
                vote: reader.array()?,
                node: reader.array()?,
                key: reader.array()?,
                stake: u64::from_be_bytes(reader.array()?),
                possession: None,
            };
            if let Some(keys) = earlier.iter().find(|keys| keys.vote == voter.vote) {
                (voter.node, voter.key) = (keys.node, keys.key);
                // A wrong proof must not hide that the right one can still be found.
                voter.possession = keys.possession.clone().filter(|possession| {
                    holds_key(&SolanaExtraSignerV1 {
                        vote: keys.vote,
                        key: keys.key.to_vec(),
                        possession: possession.clone(),
                    })
                });
            }
            (voter.key != [0; 48]).then_some(voter)
        })
        .collect()
}

/// The proof of possession that follows `key` in the `data` of an instruction for the vote account
/// `vote`. The vote program wants the two next to each other wherever an account gets a key.
#[must_use]
pub fn possession_in(data: &[u8], vote: &[u8; 32], key: &[u8; 48]) -> Option<Vec<u8>> {
    data.windows(48 + 96)
        .filter(|window| window[..48] == key[..])
        .map(|window| SolanaExtraSignerV1 {
            vote: *vote,
            key: key.to_vec(),
            possession: window[48..].to_vec(),
        })
        .find(holds_key)
        .map(|signer| signer.possession)
}

impl SolanaRankedCertificateV1 {
    /// Name the signers as the light client does: by their position in the stored `set`, and by
    /// their own key where `ranked` holds another one than the set.
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::UnknownRank`] or [`SolanaSourceError::MissingPossession`].
    pub fn resolve(
        &self,
        ranked: &[SolanaVoterV1],
        set: &SolanaEpochV1,
    ) -> Result<SolanaCertificateV1, SolanaSourceError> {
        let keys: Vec<_> = set
            .validators
            .chunks_exact(SOLANA_VALIDATOR_BYTES)
            .map(|record| &record[..48])
            .collect();
        let mut extra: Vec<SolanaExtraSignerV1> = Vec::new();
        let mut positions = |votes: &SolanaRankedVotesV1| {
            let mut positions = Vec::with_capacity(votes.ranks.len());
            for rank in &votes.ranks {
                let voter = ranked.get(*rank).ok_or(SolanaSourceError::UnknownRank)?;
                let known = keys.iter().position(|key| *key == voter.key).or_else(|| {
                    let at = extra.iter().position(|signer| signer.key == voter.key)?;
                    Some(keys.len() + at)
                });
                positions.push(known.map_or_else(
                    || {
                        extra.push(SolanaExtraSignerV1 {
                            vote: voter.vote,
                            key: voter.key.to_vec(),
                            possession: voter
                                .possession
                                .clone()
                                .ok_or(SolanaSourceError::MissingPossession)?,
                        });
                        Ok(keys.len() + extra.len() - 1)
                    },
                    Ok,
                )?);
            }
            Ok(positions)
        };
        let last = positions(&self.last)?;
        let notarize = self.notarize.as_ref().map(&mut positions).transpose()?;
        let votes = |votes: &SolanaRankedVotesV1, positions: Vec<usize>| {
            let mut signers = vec![0_u8; (keys.len() + extra.len()).div_ceil(8)];
            for at in positions {
                signers[at / 8] |= 1 << (at % 8);
            }
            SolanaAggregateV1 {
                signature: votes.signature.clone(),
                signers,
            }
        };
        let last = votes(&self.last, last);
        Ok(SolanaCertificateV1 {
            slot: self.slot,
            block_id: self.block_id,
            votes: match self.notarize.as_ref().zip(notarize) {
                None => SolanaVotesV1::Fast(last),
                Some((notarize, positions)) => SolanaVotesV1::Slow(SolanaSlowVotesV1 {
                    notarize: votes(notarize, positions),
                    finalize: last,
                }),
            },
            extra,
        })
    }
}

/// An event of the SCCP program and its witness account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaWitnessV1 {
    /// The SCCP program.
    pub program: [u8; 32],
    /// The bridge account, or zeros for a validator set.
    pub bridge: [u8; 32],
    /// Kind byte and body of the event.
    pub event: Vec<u8>,
    /// Nonce authority.
    pub authority: [u8; 32],
    /// Blockhash from which its nonce derives: the last one before the block that created it.
    pub nonce_preimage: [u8; 32],
}

impl SolanaWitnessV1 {
    /// Address of the witness account, or `None` if these values have no address.
    #[must_use]
    pub fn account(&self) -> Option<[u8; 32]> {
        let id = event_id(&self.bridge, &self.event);
        find_program_address(&[b"witness", &id, &self.authority], &self.program)
            .map(|(address, _)| address)
    }

    /// Address of the account in which the program notes the spends of the witness, or `None` if
    /// these values have no address.
    #[must_use]
    pub fn locator(&self) -> Option<[u8; 32]> {
        find_program_address(&[b"locator", &self.account()?], &self.program)
            .map(|(address, _)| address)
    }

    /// The nonce that derives from [`nonce_preimage`](Self::nonce_preimage). A transaction that
    /// spends it names it in place of a recent blockhash.
    #[must_use]
    pub fn nonce(&self) -> [u8; 32] {
        nonce_of(&self.nonce_preimage)
    }

    /// The bump seed with which `account` is the witness account.
    fn bump_of(&self, account: &[u8]) -> Option<u8> {
        let id = event_id(&self.bridge, &self.event);
        let seeds: [&[u8]; 3] = [b"witness", &id, &self.authority];
        (0..=u8::MAX)
            .rev()
            .find(|bump| program_address(&seeds, *bump, &self.program) == account)
    }
}

/// A complete block and its Merkle tree.
#[derive(Clone, Debug)]
pub struct SolanaShredBlockV1 {
    slot: u64,
    parent: (u64, [u8; 32]),
    replaced_parent: bool,
    shred_version: u16,
    shreds: Vec<Vec<u8>>,
    /// Shreds of each component. A component starts at a set boundary.
    components: Vec<Range<usize>>,
    /// Levels of the tree over the FEC sets, the leaves first.
    levels: Vec<Vec<[u8; 32]>>,
}

/// The bytes of a data shred that its Merkle leaf covers, and its Merkle proof.
fn split(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let body = raw.get(SIGNATURE_BYTES..)?;
    let signed = match body.first()? & 0xf0 {
        0x90 => SIGNED_BYTES,
        0xb0 => RESIGNED_BYTES,
        _ => return None,
    };
    (raw.len() == SOLANA_DATA_SHRED_BYTES)
        .then(|| (&body[..signed], &body[signed..signed + PROOF_BYTES]))
}

impl SolanaShredBlockV1 {
    /// Read a block from its data shreds in order.
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::IncompleteBlock`] unless the shreds are one whole block, and
    /// [`SolanaSourceError::MissingHeader`] if the block does not start with a header.
    pub fn new(shreds: Vec<Vec<u8>>) -> Result<Self, SolanaSourceError> {
        let mut roots = Vec::new();
        let mut components = Vec::new();
        let mut identity = None;
        let mut start = 0;
        let mut parent = None;
        let mut replacement = None;
        for (at, raw) in shreds.iter().enumerate() {
            let (signed, proof) = split(raw).ok_or(SolanaSourceError::IncompleteBlock)?;
            let shred = DataShred::parse(signed).ok_or(SolanaSourceError::IncompleteBlock)?;
            let root = set_root(shred_leaf(signed), shred.index, proof);
            let identity = *identity.get_or_insert((shred.slot, shred.shred_version));
            if at % SET == 0 {
                roots.push(root.ok_or(SolanaSourceError::IncompleteBlock)?);
            }
            if usize::try_from(shred.index) != Ok(at)
                || (shred.slot, shred.shred_version) != identity
                || root != roots.last().copied()
            {
                return Err(SolanaSourceError::IncompleteBlock);
            }
            if at == 0 {
                parent = header_parent(shred.data);
            } else if at == start {
                replacement = replacement_parent(shred.data).or(replacement);
            }
            if shred.completes {
                components.push(start..at + 1);
                start = at + 1;
            }
        }
        let (slot, shred_version) = identity.ok_or(SolanaSourceError::IncompleteBlock)?;
        if start != shreds.len() || shreds.len() % SET != 0 {
            return Err(SolanaSourceError::IncompleteBlock);
        }
        let header_parent = parent.ok_or(SolanaSourceError::MissingHeader)?;
        // The block id commits to the parent on which the block's transactions were executed.
        let (parent_slot, parent_id) = replacement.unwrap_or(header_parent);
        let set_count =
            u32::try_from(roots.len()).map_err(|_| SolanaSourceError::IncompleteBlock)?;
        roots.push(parent_leaf(parent_slot, &parent_id, set_count));
        let mut levels = vec![roots];
        while let Some(level) = levels.last().filter(|level| level.len() > 1) {
            let next = level
                .chunks(2)
                .map(|pair| join(&pair[0], &pair[pair.len() - 1]))
                .collect();
            levels.push(next);
        }
        Ok(Self {
            slot,
            parent: (parent_slot, parent_id),
            replaced_parent: replacement.is_some(),
            shred_version,
            shreds,
            components,
            levels,
        })
    }

    /// Slot of the block.
    #[must_use]
    pub const fn slot(&self) -> u64 {
        self.slot
    }

    /// Slot and block id of the parent.
    #[must_use]
    pub const fn parent(&self) -> (u64, [u8; 32]) {
        self.parent
    }

    /// Whether the leader replaced the header's parent within the block. Such a block proves
    /// nothing, because what stands before the change was never executed.
    #[must_use]
    pub const fn replaced_parent(&self) -> bool {
        self.replaced_parent
    }

    /// Shred version of the cluster.
    #[must_use]
    pub const fn shred_version(&self) -> u16 {
        self.shred_version
    }

    /// The data shreds that the block was read from, in order.
    #[must_use]
    pub fn shreds(&self) -> &[Vec<u8>] {
        &self.shreds
    }

    /// The block id that validators sign.
    #[must_use]
    pub fn block_id(&self) -> [u8; 32] {
        self.levels[self.levels.len() - 1][0]
    }

    fn path(&self, leaf: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.levels.len() * SIBLING_BYTES);
        let mut at = leaf;
        for level in &self.levels[..self.levels.len() - 1] {
            let sibling = level.get(at ^ 1).unwrap_or(&level[at]);
            out.extend_from_slice(&sibling[..SIBLING_BYTES]);
            at /= 2;
        }
        out
    }

    /// The link from this block to its parent.
    #[must_use]
    pub fn link(&self) -> SolanaParentLinkV1 {
        let set_count = self.shreds.len() / SET;
        SolanaParentLinkV1 {
            parent_slot: self.parent.0,
            parent_id: self.parent.1,
            set_count: u32::try_from(set_count).expect("counted when read"),
            path: self.path(set_count),
        }
    }

    fn signed(&self, at: usize) -> (&[u8], &[u8]) {
        split(&self.shreds[at]).expect("checked when read")
    }

    fn data(&self, at: usize) -> &[u8] {
        DataShred::parse(self.signed(at).0)
            .expect("checked when read")
            .data
    }

    fn shred(&self, at: usize) -> SolanaShredV1 {
        let (signed, proof) = self.signed(at);
        SolanaShredV1 {
            signed: signed.to_vec(),
            proof: proof.to_vec(),
            path: self.path(at / SET),
        }
    }

    fn fec_set(&self, number: usize) -> SolanaFecSetV1 {
        let first = number * SET;
        let (_, proof) = self.signed(first);
        SolanaFecSetV1 {
            shreds: (first..first + SET)
                .flat_map(|at| self.signed(at).0.iter().copied())
                .collect(),
            coding: proof[PROOF_BYTES - SIBLING_BYTES..].to_vec(),
            path: self.path(number),
        }
    }

    fn component(&self, shreds: Range<usize>) -> Vec<u8> {
        shreds
            .flat_map(|at| self.data(at).iter().copied())
            .collect()
    }

    /// The data of each component after the header, for tests on whole blocks.
    #[cfg(test)]
    pub(crate) fn batches(&self) -> impl Iterator<Item = Vec<u8>> + '_ {
        self.components
            .iter()
            .filter(|range| range.start != 0)
            .map(|range| self.component(range.clone()))
    }

    fn footer_at(&self) -> Result<&Range<usize>, SolanaSourceError> {
        self.components
            .iter()
            .rev()
            .find(|range| range.start != 0 && footer_time(self.data(range.start)).is_some())
            .ok_or(SolanaSourceError::MissingFooter)
    }

    /// The footer with the shred before it.
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::MissingFooter`].
    pub fn footer(&self) -> Result<SolanaFooterV1, SolanaSourceError> {
        let start = self.footer_at()?.start;
        Ok(SolanaFooterV1 {
            before: self.shred(start - 1),
            first: self.shred(start),
        })
    }

    /// The certificate of an earlier block that this block's footer carries.
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::MissingFooter`] for a block without a readable footer.
    pub fn carried_certificate(
        &self,
    ) -> Result<Option<SolanaRankedCertificateV1>, SolanaSourceError> {
        let bytes = self.component(self.footer_at()?.clone());
        let read = || {
            let mut reader = Reader::new(&bytes);
            // Entry count, marker version, kind, length, footer version, bank hash and clock.
            reader.take(8 + 2 + 1 + 2 + 1 + 32 + 8)?;
            let agent = usize::from(reader.u8()?);
            reader.take(agent)?;
            if reader.u8()? == 0 {
                return Some(None);
            }
            Some(Some(SolanaRankedCertificateV1 {
                slot: reader.u64()?,
                block_id: reader.array()?,
                last: SolanaRankedVotesV1::read(&mut reader)?,
                notarize: if reader.u8()? == 0 {
                    None
                } else {
                    Some(SolanaRankedVotesV1::read(&mut reader)?)
                },
            }))
        };
        read().ok_or(SolanaSourceError::MissingFooter)
    }

    /// Prove this block under the certificate of `links[0]`'s block. `links` are the links of the
    /// blocks from the certified one down to this block's child; without any, the certificate is
    /// this block's own. The light client refuses the proof if the block [replaced its
    /// parent](Self::replaced_parent).
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::MissingFooter`].
    pub fn block_proof(
        &self,
        certificate: SolanaCertificateV1,
        mut links: Vec<SolanaParentLinkV1>,
    ) -> Result<SolanaBlockProofV1, SolanaSourceError> {
        links.push(self.link());
        Ok(SolanaBlockProofV1 {
            certificate,
            links,
            header: self.shred(0),
            footer: self.footer()?,
        })
    }

    /// Prove that this block spends the nonce of `witness`.
    ///
    /// # Errors
    ///
    /// Returns [`SolanaSourceError::MissingWitness`] if no transaction does.
    pub fn witness_proof(
        &self,
        block: SolanaBlockProofV1,
        witness: &SolanaWitnessV1,
    ) -> Result<SolanaSourceProofV1, SolanaSourceError> {
        self.spend_proof(block, witness, |account| witness.bump_of(account))
    }

    /// The proof of [`Self::witness_proof`] for the first account that spends the nonce of
    /// `witness` and has a bump seed.
    pub(crate) fn spend_proof(
        &self,
        block: SolanaBlockProofV1,
        witness: &SolanaWitnessV1,
        bump_of: impl Fn(&[u8]) -> Option<u8>,
    ) -> Result<SolanaSourceProofV1, SolanaSourceError> {
        let nonce = witness.nonce();
        for range in self.components.iter().filter(|range| range.start != 0) {
            let bytes = self.component(range.clone());
            let Some((found, bump)) = transactions(&bytes).find_map(|found| {
                let (account, value) = found.transaction?.spent_nonce()?;
                let bump = (value == nonce).then(|| bump_of(account))??;
                Some((found, bump))
            }) else {
                continue;
            };
            let mut sets = 0;
            let mut held = 0;
            while held < found.end {
                let first = range.start + sets * SET;
                held += (first..first + SET)
                    .map(|at| self.data(at).len())
                    .sum::<usize>();
                sets += 1;
            }
            let first = range.start / SET;
            return Ok(SolanaSourceProofV1 {
                block,
                before: self.shred(range.start - 1),
                batch: (first..first + sets).map(|at| self.fec_set(at)).collect(),
                entry: found.entry,
                transaction: found.index,
                program: witness.program,
                bridge: witness.bridge,
                event: witness.event.clone(),
                authority: witness.authority,
                bump,
                nonce_preimage: witness.nonce_preimage,
            });
        }
        Err(SolanaSourceError::MissingWitness)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(vote: u8, node: u8, key: u8, stake: u64) -> Vec<u8> {
        [
            &[vote; 32][..],
            &[node; 32],
            &[key; 48],
            &stake.to_be_bytes(),
        ]
        .concat()
    }

    fn voter(vote: u8, node: u8, key: u8, stake: u64) -> SolanaVoterV1 {
        SolanaVoterV1 {
            vote: [vote; 32],
            node: [node; 32],
            key: [key; 48],
            stake,
            possession: None,
        }
    }

    #[test]
    fn earlier_keys_replace_recorded_ones() {
        let records = [
            record(1, 1, 1, 30),
            record(2, 2, 2, 20),
            // Closed or without a key when it was recorded.
            record(3, 0, 0xff, 10),
            record(4, 4, 0, 5),
        ]
        .concat();
        let keys = |vote: u8, node: u8, key: u8| SolanaVoterKeysV1 {
            vote: [vote; 32],
            node: [node; 32],
            key: [key; 48],
            possession: None,
        };
        let ranked = |earlier: &[SolanaVoterKeysV1]| rank_voters(&voters_with(&records, earlier));
        let recorded = [
            voter(1, 1, 1, 30),
            voter(2, 2, 2, 20),
            voter(3, 0, 0xff, 10),
        ];
        assert_eq!(ranked(&[]), recorded);
        assert_eq!(ranked(&[keys(9, 9, 9)]), recorded, "no staked account");
        assert_eq!(
            ranked(&[keys(2, 2, 7), keys(3, 3, 3), keys(4, 4, 4)]),
            [
                voter(1, 1, 1, 30),
                voter(2, 2, 7, 20),
                voter(3, 3, 3, 10),
                voter(4, 4, 4, 5)
            ]
        );
        assert_eq!(
            ranked(&[keys(2, 1, 2), keys(3, 3, 3)]),
            [voter(3, 3, 3, 10)],
            "two accounts shared a node identity, so Solana ranked neither"
        );
        assert_eq!(
            ranked(&[keys(1, 1, 0)]),
            recorded[1..],
            "an account got its key too late"
        );
    }

    #[test]
    fn a_noted_proof_counts_only_if_it_is_right() {
        let mut cluster = crate::test_support::solana::SyntheticSolanaClusterV1::new(&[1]);
        let vote = cluster.voters[0].vote;
        let key = cluster.add_key(5);
        let proof = cluster.possession(&vote, &key);
        let voter = |possession: Option<Vec<u8>>| {
            let keys = SolanaVoterKeysV1 {
                vote,
                node: [3; 32],
                key,
                possession,
            };
            voters_with(&cluster.accounts(), &[keys])[0]
                .possession
                .clone()
        };
        assert_eq!(voter(Some(proof.clone())), Some(proof));
        let stranger = cluster.possession(&[8; 32], &key);
        for wrong in [None, Some(stranger), Some(Vec::new())] {
            assert_eq!(voter(wrong), None);
        }
    }

    #[test]
    fn a_proof_of_possession_is_found_in_an_instruction() {
        let mut cluster = crate::test_support::solana::SyntheticSolanaClusterV1::new(&[1]);
        let vote = cluster.voters[0].vote;
        let key = cluster.add_key(5);
        let proof = cluster.possession(&vote, &key);
        // The number of the instruction, the new authority, the kind, the key and its proof.
        let data = [&[1, 0, 0, 0][..], &[7; 32], &[2, 0, 0, 0], &key, &proof].concat();
        assert_eq!(possession_in(&data, &vote, &key), Some(proof.clone()));
        assert_eq!(
            possession_in(&[&key[..], &data].concat(), &vote, &key),
            Some(proof),
            "the key stands there twice"
        );
        assert_eq!(
            possession_in(&data, &[8; 32], &key),
            None,
            "another account"
        );
        assert_eq!(
            possession_in(&data, &vote, &cluster.voters[0].key),
            None,
            "another key"
        );
        assert_eq!(possession_in(&data[..data.len() - 1], &vote, &key), None);
    }

    #[test]
    fn a_set_account_holds_the_records_of_its_epoch() {
        let records = [record(1, 2, 3, 4), record(5, 6, 7, 8)].concat();
        let mut data = [&b"SCCPset1"[..], &[9; 32], &7_u64.to_be_bytes(), &[5; 32]].concat();
        data.extend_from_slice(&2_u32.to_be_bytes());
        data.extend_from_slice(&[0xee; 8 + 32]);
        data.push(1);
        data.extend_from_slice(&records);
        let recorded = SolanaRecordedSetV1 {
            author: [9; 32],
            epoch: 7,
            accounts: &records,
        };
        assert_eq!(SolanaRecordedSetV1::read(&data), Some(recorded));
        assert_eq!(SolanaRecordedSetV1::read(&data[..data.len() - 1]), None);
        data.push(0xff);
        assert_eq!(SolanaRecordedSetV1::read(&data), Some(recorded));
        for at in [0, 124] {
            let mut other = data.clone();
            other[at] ^= 1;
            assert_eq!(SolanaRecordedSetV1::read(&other), None);
        }
        assert_eq!(epoch_holder(b"SCCPepo1"), None);
        assert_eq!(
            epoch_holder(&[&b"SCCPepo1"[..], &[3; 32]].concat()),
            Some([3; 32])
        );
        assert_ne!(epoch_address(&[1; 32], 7), epoch_address(&[1; 32], 8));
        assert_ne!(epoch_address(&[1; 32], 7), epoch_address(&[2; 32], 7));
    }

    #[test]
    fn a_recorded_set_keeps_the_order_of_accounts_and_ranks_by_stake() {
        let accounts = [(1, 5), (2, 9), (3, 9)]
            .map(|(vote, stake)| record(vote, vote, 10 - vote, stake))
            .concat();
        let set = recorded_set(7, [8; 32], 9, &accounts);
        assert_eq!(
            (set.epoch, set.set_program, set.shred_version),
            (7, [8; 32], 9)
        );
        let stored: Vec<_> = set
            .validators
            .chunks_exact(SOLANA_VALIDATOR_BYTES)
            .map(|record| record[0])
            .collect();
        assert_eq!(stored, [9, 8, 7]);
        // Equal stakes rank by key.
        assert_eq!(
            set_voters(&set),
            [voter(0, 0, 7, 9), voter(0, 0, 8, 9), voter(0, 0, 9, 5)]
        );
    }

    #[test]
    fn an_event_and_its_witness_have_their_own_addresses() {
        let witness = SolanaWitnessV1 {
            program: [1; 32],
            bridge: [2; 32],
            event: vec![5, 6],
            authority: [3; 32],
            nonce_preimage: [4; 32],
        };
        let address = |witness: &SolanaWitnessV1| {
            event_address(&witness.program, &witness.bridge, &witness.event).expect("address")
        };
        let account = |witness: &SolanaWitnessV1| witness.account().expect("address");
        assert_ne!(address(&witness), account(&witness));
        assert!(witness.bump_of(&account(&witness)).is_some());
        assert_eq!(witness.bump_of(&address(&witness)), None);
        let changes: [fn(&mut SolanaWitnessV1); 3] = [
            |witness| witness.program = [9; 32],
            |witness| witness.bridge = [9; 32],
            |witness| witness.event[1] = 9,
        ];
        for change in changes {
            let mut other = witness.clone();
            change(&mut other);
            assert_ne!(address(&other), address(&witness));
            assert_ne!(account(&other), account(&witness));
        }
        // Anyone can witness an event, each in an account of their own.
        let mut other = witness.clone();
        other.authority = [9; 32];
        assert_eq!(address(&other), address(&witness));
        assert_ne!(account(&other), account(&witness));
        assert_eq!(other.nonce(), witness.nonce());
        other.nonce_preimage = [9; 32];
        assert_ne!(other.nonce(), witness.nonce());
        assert!(witness.locator().is_some() && witness.locator() != witness.account());
    }

    #[test]
    fn a_locator_names_the_last_spend() {
        let read = |spent: u64| {
            let slots = [7, spent, 5].map(u64::to_be_bytes).concat();
            SolanaLocatorV1::read(&[&b"SCCPloc1"[..], &[1; 32], &[2; 32], &slots].concat())
        };
        let located = SolanaLocatorV1 {
            record: [1; 32],
            authority: [2; 32],
            spent_slot: Some(6),
            origin_slot: 5,
        };
        assert_eq!(read(6), Some(located));
        assert_eq!(read(0).expect("locator").spent_slot, None);
        assert_eq!(SolanaLocatorV1::read(&[0; SolanaLocatorV1::BYTES]), None);
        assert_eq!(SolanaLocatorV1::read(b"SCCPloc1"), None);
    }
}
