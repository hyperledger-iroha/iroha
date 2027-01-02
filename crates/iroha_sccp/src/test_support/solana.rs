//! Synthetic Solana cluster: blocks of data shreds, footers and BLS certificates
//! (`specs/sccp_solana.md` §5).

use std::collections::BTreeMap;

use blstrs::{G1Projective, G2Projective, Scalar};
use group::{Curve as _, Group as _};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcBootstrapV1, SccpLightClientParamsV1},
};

use crate::{
    light_client::{
        SccpLcBootstrapDataV1,
        profile::{SOLANA_TESTNET, SolanaChainProfileV1},
        solana::{
            SOLANA_ACCOUNT_BYTES, SolanaAggregateV1, SolanaBlockProofV1, SolanaCertificateV1,
            SolanaEpochV1, SolanaExtraSignerV1, SolanaLcBootstrapV1, SolanaSetHandoverV1,
            SolanaSlowVotesV1, SolanaSourceProofV1, SolanaVotesV1,
        },
    },
    solana_native::{SHREDS_PER_SET, SIBLING_BYTES, join, nonce_of, program_address, shred_leaf},
    solana_source::{
        SolanaRankedCertificateV1, SolanaRankedVotesV1, SolanaShredBlockV1, SolanaVoterV1,
        SolanaWitnessV1, rank_voters, set_event,
    },
    v1::hashes::keccak256,
};

const SET: usize = SHREDS_PER_SET as usize;
/// Most data that a shred of the synthetic cluster carries.
const DATA_BYTES: usize = 963;

/// The clusters' schedule: epochs of regular length from slot 0.
#[must_use]
pub const fn synthetic_profile(supported_until_ms: u64) -> SolanaChainProfileV1 {
    SolanaChainProfileV1::with_schedule(SOLANA_TESTNET, 0, 0, 432_000)
        .with_supported_until_ms(supported_until_ms)
}

/// Raw data shreds of a block whose components are `components`.
///
/// # Panics
/// Panics if the block exceeds the format's counters.
#[must_use]
pub fn shreds(slot: u64, parent_slot: u64, version: u16, components: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    for (number, component) in components.iter().enumerate() {
        // Every component fills whole FEC sets, whose last shreds are empty.
        let count = component
            .len()
            .div_ceil(DATA_BYTES)
            .max(1)
            .next_multiple_of(SET);
        for at in 0..count {
            let data = component.chunks(DATA_BYTES).nth(at).unwrap_or(&[]);
            let index = out.len();
            let mut raw = vec![0_u8; 1_203];
            raw[..64].fill(0x5a);
            raw[64] = 0x96;
            raw[65..73].copy_from_slice(&slot.to_le_bytes());
            raw[73..77].copy_from_slice(&u32::try_from(index).unwrap().to_le_bytes());
            raw[77..79].copy_from_slice(&version.to_le_bytes());
            raw[79..83].copy_from_slice(&u32::try_from(index / SET * SET).unwrap().to_le_bytes());
            raw[83..85].copy_from_slice(&u16::try_from(slot - parent_slot).unwrap().to_le_bytes());
            raw[85] = match (at + 1 == count, number + 1 == components.len()) {
                (true, true) => 0xc0,
                (true, false) => 0x40,
                _ => 0,
            };
            raw[86..88].copy_from_slice(&u16::try_from(88 + data.len()).unwrap().to_le_bytes());
            raw[88..88 + data.len()].copy_from_slice(data);
            out.push(raw);
        }
    }
    for (number, set) in out.chunks_mut(SET).enumerate() {
        // The tree over 32 data shreds and a node for the coding shreds.
        let coding = keccak256(&[b"coding shreds", &number.to_le_bytes()]);
        let mut level: Vec<_> = set.iter().map(|raw| shred_leaf(&raw[64..1_083])).collect();
        let mut start = 1_083;
        while level.len() > 1 {
            for (at, raw) in set.iter_mut().enumerate() {
                let sibling = level[(at >> ((start - 1_083) / SIBLING_BYTES)) ^ 1];
                raw[start..start + SIBLING_BYTES].copy_from_slice(&sibling[..SIBLING_BYTES]);
            }
            level = level
                .chunks(2)
                .map(|pair| join(&pair[0], &pair[1]))
                .collect();
            start += SIBLING_BYTES;
        }
        for raw in set {
            raw[start..].copy_from_slice(&coding[..SIBLING_BYTES]);
        }
    }
    out
}

fn marker(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 8];
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&u16::try_from(body.len() + 1).unwrap().to_le_bytes());
    out.push(1);
    out.extend_from_slice(body);
    out
}

/// A block header (`kind` 1) or a replacement of the parent (`kind` 2).
#[must_use]
pub fn parent_marker(kind: u8, parent: (u64, [u8; 32])) -> Vec<u8> {
    marker(kind, &[&parent.0.to_le_bytes()[..], &parent.1].concat())
}

/// A footer that carries the certificate of an earlier block, or none.
///
/// # Panics
/// Panics if the certificate exceeds the format's counters.
#[must_use]
pub fn footer(time_ms: u64, certificate: Option<&SolanaRankedCertificateV1>) -> Vec<u8> {
    let votes = |votes: &SolanaRankedVotesV1| {
        let bits = votes.ranks.last().map_or(0, |last| last + 1);
        let mut bitmap = vec![0_u8; 3 + bits.div_ceil(8)];
        bitmap[1..3].copy_from_slice(&u16::try_from(bits).unwrap().to_le_bytes());
        for rank in &votes.ranks {
            bitmap[3 + rank / 8] |= 1 << (rank % 8);
        }
        let length = u16::try_from(bitmap.len()).unwrap().to_le_bytes();
        [&votes.signature[..], &length, &bitmap].concat()
    };
    let mut body = vec![0xba; 32];
    body.extend_from_slice(&(time_ms * 1_000_000).to_le_bytes());
    body.extend_from_slice(b"\x04test");
    if let Some(certificate) = certificate {
        body.push(1);
        body.extend_from_slice(&certificate.slot.to_le_bytes());
        body.extend_from_slice(&certificate.block_id);
        body.extend(votes(&certificate.last));
        body.push(u8::from(certificate.notarize.is_some()));
        body.extend(certificate.notarize.iter().flat_map(votes));
    } else {
        body.push(0);
    }
    // No reward certificates.
    body.extend_from_slice(&[0, 0]);
    marker(0, &body)
}

/// An entry batch.
#[must_use]
pub fn batch(entries: &[Vec<Vec<u8>>]) -> Vec<u8> {
    let mut out = u64::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
    for entry in entries {
        out.extend_from_slice(&1_u64.to_le_bytes());
        out.extend_from_slice(&[0xe7; 32]);
        out.extend_from_slice(&u64::try_from(entry.len()).unwrap().to_le_bytes());
        out.extend(entry.iter().flatten());
    }
    out
}

/// A transaction that advances the nonce `value` of `account`, in the legacy or version-0
/// format.
#[must_use]
pub fn nonce_transaction(versioned: bool, account: &[u8; 32], value: &[u8; 32]) -> Vec<u8> {
    let mut out = vec![1];
    out.extend_from_slice(&[0x51; 64]);
    if versioned {
        out.push(0x80);
    }
    // One signer; the system program and the recent-blockhashes sysvar are read-only.
    out.extend_from_slice(&[1, 0, 2, 4]);
    for key in [&[0xfe; 32], account, &[0xb1; 32], &[0; 32]] {
        out.extend_from_slice(key);
    }
    out.extend_from_slice(value);
    out.extend_from_slice(&[1, 3, 3, 1, 2, 0, 4, 4, 0, 0, 0]);
    if versioned {
        out.push(0);
    }
    out
}

/// Bytes that a reader of the version-1 format accepts, with the program and accounts of
/// [`nonce_transaction`].
#[must_use]
pub fn version_1_transaction(account: &[u8; 32], value: &[u8; 32]) -> Vec<u8> {
    let mut out = vec![0x81, 1, 0, 2];
    // A priority fee of 8 bytes and a compute limit of 4 bytes.
    out.extend_from_slice(&0b111_u32.to_le_bytes());
    out.extend_from_slice(value);
    out.extend_from_slice(&[1, 4]);
    for key in [&[0xfe; 32], account, &[0xb1; 32], &[0; 32]] {
        out.extend_from_slice(key);
    }
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(&[3, 3, 4, 0]);
    out.extend_from_slice(&[1, 2, 0, 4, 0, 0, 0]);
    out.extend_from_slice(&[0x51; 64]);
    out
}

/// Validators that sign blocks with known keys.
#[derive(Clone, Debug)]
pub struct SyntheticSolanaClusterV1 {
    /// Shred version.
    pub shred_version: u16,
    /// The SCCP program of the cluster.
    pub program: [u8; 32],
    /// Vote accounts in ascending order.
    pub voters: Vec<SolanaVoterV1>,
    secrets: BTreeMap<[u8; 48], Scalar>,
}

/// How validators finalize a synthetic block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntheticVotes<'a> {
    /// These voters notarize it.
    Fast(&'a [usize]),
    /// The first ones notarize it, the second ones finalize it.
    Slow(&'a [usize], &'a [usize]),
}

impl SyntheticSolanaClusterV1 {
    /// A cluster with one voter for each stake.
    #[must_use]
    pub fn new(stakes: &[u64]) -> Self {
        let mut cluster = Self {
            shred_version: 9_065,
            program: [0x91; 32],
            voters: Vec::new(),
            secrets: BTreeMap::new(),
        };
        for (at, stake) in (0_u64..).zip(stakes) {
            let mut vote = [0x11; 32];
            vote[..8].copy_from_slice(&at.to_be_bytes());
            let mut node = [0x22; 32];
            node[..8].copy_from_slice(&at.to_be_bytes());
            let key = cluster.add_key(at + 7);
            cluster.voters.push(SolanaVoterV1 {
                vote,
                node,
                key,
                stake: *stake,
                possession: None,
            });
        }
        cluster
    }

    /// Learn the key of `secret`.
    pub fn add_key(&mut self, secret: u64) -> [u8; 48] {
        let secret = Scalar::from(secret);
        let key = (G1Projective::generator() * secret)
            .to_affine()
            .to_compressed();
        self.secrets.insert(key, secret);
        key
    }

    fn sign(&self, keys: &[[u8; 48]], message: &[u8], suite: &[u8]) -> Vec<u8> {
        let secret: Scalar = keys.iter().map(|key| self.secrets[key]).sum();
        (G2Projective::hash_to_curve(message, suite, &[]) * secret)
            .to_affine()
            .to_compressed()
            .to_vec()
    }

    /// The proof of possession of `key` for the account `vote`.
    #[must_use]
    pub fn possession(&self, vote: &[u8; 32], key: &[u8; 48]) -> Vec<u8> {
        self.possession_by(key, vote, key)
    }

    /// The proof of possession of `key` for `vote`, signed with the key `signer`.
    fn possession_by(&self, signer: &[u8; 48], vote: &[u8; 32], key: &[u8; 48]) -> Vec<u8> {
        let message = [&b"ALPENGLOW"[..], vote, key].concat();
        self.sign(
            &[*signer],
            &message,
            b"BLS_POP_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_",
        )
    }

    /// An extra signer that holds `key`.
    #[must_use]
    pub fn extra(&self, vote: [u8; 32], key: [u8; 48]) -> SolanaExtraSignerV1 {
        SolanaExtraSignerV1 {
            vote,
            key: key.to_vec(),
            possession: self.possession(&vote, &key),
        }
    }

    /// A forger's extra signer: the key of `secret` minus the keys of `voters`. In an aggregate with
    /// theirs it cancels them, so `secret` alone signs for all. Its secret is unknown to the forger,
    /// and its proof of possession, made with `secret`, is the best that the forger has.
    ///
    /// # Panics
    /// Panics if a voter does not exist.
    pub fn rogue(&mut self, vote: [u8; 32], secret: u64, voters: &[usize]) -> SolanaExtraSignerV1 {
        let own = self.add_key(secret);
        let others: Scalar = voters
            .iter()
            .map(|at| self.secrets[&self.voters[*at].key])
            .sum();
        // The cluster knows every secret, so it can name the sum that the forger's signature has.
        let secret = Scalar::from(secret) - others;
        let key = (G1Projective::generator() * secret)
            .to_affine()
            .to_compressed();
        self.secrets.insert(key, secret);
        SolanaExtraSignerV1 {
            vote,
            key: key.to_vec(),
            possession: self.possession_by(&own, &vote, &key),
        }
    }

    /// The accounts of a validator-set event.
    #[must_use]
    pub fn accounts(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.voters.len() * SOLANA_ACCOUNT_BYTES);
        for voter in &self.voters {
            out.extend_from_slice(&voter.vote);
            out.extend_from_slice(&voter.node);
            out.extend_from_slice(&voter.key);
            out.extend_from_slice(&voter.stake.to_be_bytes());
        }
        out
    }

    /// The stored set of `epoch`, if every voter counts.
    #[must_use]
    pub fn set(&self, epoch: u64) -> SolanaEpochV1 {
        SolanaEpochV1 {
            epoch,
            set_program: self.program,
            shred_version: self.shred_version,
            validators: self
                .voters
                .iter()
                .flat_map(|voter| voter.key.into_iter().chain(voter.stake.to_be_bytes()))
                .collect(),
        }
    }

    /// The votes of `voters` for one message. Numbers after the voters name `extra` signers.
    #[must_use]
    pub fn votes(
        &self,
        voters: &[usize],
        extra: &[SolanaExtraSignerV1],
        message: &[u8],
    ) -> SolanaAggregateV1 {
        let known: Vec<[u8; 48]> = (self.voters.iter().map(|voter| voter.key))
            .chain(
                extra
                    .iter()
                    .map(|signer| signer.key.as_slice().try_into().unwrap()),
            )
            .collect();
        let mut signers = vec![0; known.len().div_ceil(8)];
        for at in voters {
            signers[at / 8] |= 1 << (at % 8);
        }
        let keys: Vec<_> = voters.iter().map(|at| known[*at]).collect();
        SolanaAggregateV1 {
            signature: self.sign(&keys, message, iroha_crypto::ETHEREUM_BLS_POP_DST),
            signers,
        }
    }

    /// The notarization message of a block.
    #[must_use]
    pub fn notarization(&self, slot: u64, block_id: &[u8; 32]) -> Vec<u8> {
        [
            &[1][..],
            &slot.to_le_bytes(),
            block_id,
            &self.shred_version.to_le_bytes(),
        ]
        .concat()
    }

    /// The finalization message of a slot.
    #[must_use]
    pub fn finalization(&self, slot: u64) -> Vec<u8> {
        [
            &[2][..],
            &slot.to_le_bytes(),
            &self.shred_version.to_le_bytes(),
        ]
        .concat()
    }

    /// A certificate of a block.
    #[must_use]
    pub fn certificate(
        &self,
        slot: u64,
        block_id: [u8; 32],
        votes: SyntheticVotes<'_>,
    ) -> SolanaCertificateV1 {
        self.certificate_with(slot, block_id, votes, Vec::new())
    }

    /// A certificate of a block with `extra` signers, whose numbers follow those of the voters.
    #[must_use]
    pub fn certificate_with(
        &self,
        slot: u64,
        block_id: [u8; 32],
        votes: SyntheticVotes<'_>,
        extra: Vec<SolanaExtraSignerV1>,
    ) -> SolanaCertificateV1 {
        let notarization = self.notarization(slot, &block_id);
        SolanaCertificateV1 {
            slot,
            block_id,
            votes: match votes {
                SyntheticVotes::Fast(voters) => {
                    SolanaVotesV1::Fast(self.votes(voters, &extra, &notarization))
                }
                SyntheticVotes::Slow(notarize, finalize) => {
                    SolanaVotesV1::Slow(SolanaSlowVotesV1 {
                        notarize: self.votes(notarize, &extra, &notarization),
                        finalize: self.votes(finalize, &extra, &self.finalization(slot)),
                    })
                }
            },
            extra,
        }
    }

    /// A certificate of a block, as a later footer carries it.
    ///
    /// # Panics
    /// Panics if a voter has no rank.
    #[must_use]
    pub fn ranked_certificate(
        &self,
        slot: u64,
        block_id: [u8; 32],
        votes: SyntheticVotes<'_>,
    ) -> SolanaRankedCertificateV1 {
        let ranking = rank_voters(&self.voters);
        let ranked = |voters: &[usize], votes: SolanaAggregateV1| {
            let rank = |at: &usize| {
                let key = self.voters[*at].key;
                ranking.iter().position(|voter| voter.key == key).unwrap()
            };
            let mut ranks: Vec<_> = voters.iter().map(rank).collect();
            ranks.sort_unstable();
            SolanaRankedVotesV1 {
                signature: votes.signature,
                ranks,
            }
        };
        let certificate = self.certificate(slot, block_id, votes);
        let (last, notarize) = match (certificate.votes, votes) {
            (SolanaVotesV1::Fast(votes), SyntheticVotes::Fast(voters)) => {
                (ranked(voters, votes), None)
            }
            (SolanaVotesV1::Slow(votes), SyntheticVotes::Slow(notarize, finalize)) => (
                ranked(finalize, votes.finalize),
                Some(ranked(notarize, votes.notarize)),
            ),
            _ => unreachable!("the certificate has the kind of its votes"),
        };
        SolanaRankedCertificateV1 {
            slot,
            block_id,
            last,
            notarize,
        }
    }

    /// A block with these entry batches.
    ///
    /// # Panics
    /// Panics if the block exceeds the format's counters.
    #[must_use]
    pub fn block(
        &self,
        slot: u64,
        parent: (u64, [u8; 32]),
        time_ms: u64,
        batches: &[Vec<u8>],
    ) -> SolanaShredBlockV1 {
        self.block_carrying(slot, parent, time_ms, batches, None)
    }

    /// A block with these entry batches whose footer carries `certificate`.
    ///
    /// # Panics
    /// Panics if the block exceeds the format's counters.
    #[must_use]
    pub fn block_carrying(
        &self,
        slot: u64,
        parent: (u64, [u8; 32]),
        time_ms: u64,
        batches: &[Vec<u8>],
        certificate: Option<&SolanaRankedCertificateV1>,
    ) -> SolanaShredBlockV1 {
        let components: Vec<_> = core::iter::once(parent_marker(1, parent))
            .chain(batches.iter().cloned())
            .chain([footer(time_ms, certificate), batch(&[vec![]])])
            .collect();
        SolanaShredBlockV1::new(shreds(slot, parent.0, self.shred_version, &components))
            .expect("synthetic block")
    }

    /// A proof of `block`, finalized by every voter.
    ///
    /// # Panics
    /// Panics if the block has no footer.
    #[must_use]
    pub fn block_proof(&self, block: &SolanaShredBlockV1) -> SolanaBlockProofV1 {
        let all: Vec<_> = (0..self.voters.len()).collect();
        block
            .block_proof(
                self.certificate(block.slot(), block.block_id(), SyntheticVotes::Fast(&all)),
                Vec::new(),
            )
            .expect("synthetic footer")
    }

    /// The witness of an event of the cluster's program.
    #[must_use]
    pub fn witness(&self, bridge: [u8; 32], event: Vec<u8>) -> SolanaWitnessV1 {
        SolanaWitnessV1 {
            program: self.program,
            bridge,
            event,
            authority: [0xa7; 32],
            nonce_preimage: [0xb0; 32],
        }
    }

    /// A transaction that spends the nonce of `witness`.
    #[must_use]
    pub fn witness_transaction(&self, versioned: bool, witness: &SolanaWitnessV1) -> Vec<u8> {
        let id = keccak256(&[b"SCCP/SOLANA/EVENT/V1", &witness.bridge, &witness.event]);
        let account = program_address(
            &[b"witness", &id, &witness.authority],
            u8::MAX,
            &witness.program,
        );
        nonce_transaction(versioned, &account, &nonce_of(&witness.nonce_preimage))
    }

    /// A proof of `witness` in a finalized block of `slot`.
    ///
    /// # Panics
    /// Panics if the block exceeds the format's counters.
    #[must_use]
    pub fn event_proof(
        &self,
        slot: u64,
        time_ms: u64,
        witness: &SolanaWitnessV1,
    ) -> SolanaSourceProofV1 {
        let transaction = self.witness_transaction(false, witness);
        let block = self.block(
            slot,
            (slot - 1, [0x9a; 32]),
            time_ms,
            &[batch(&[vec![transaction]])],
        );
        block
            .witness_proof(self.block_proof(&block), witness)
            .expect("synthetic witness")
    }

    /// The event that records the accounts of `next` as the validators of `epoch`.
    ///
    /// # Panics
    /// Panics if the stakes overflow.
    #[must_use]
    pub fn set_event(next: &Self, epoch: u64) -> Vec<u8> {
        set_event(epoch, &next.accounts()).expect("valid stakes")
    }

    /// A handover to `next` for `epoch`, recorded at `slot`.
    #[must_use]
    pub fn handover(
        &self,
        next: &Self,
        epoch: u64,
        slot: u64,
        time_ms: u64,
    ) -> SolanaSetHandoverV1 {
        SolanaSetHandoverV1 {
            proof: self.event_proof(
                slot,
                time_ms,
                &self.witness([0; 32], Self::set_event(next, epoch)),
            ),
            accounts: next.accounts(),
        }
    }

    /// A bootstrap of a Solana testnet client at a block of `slot`, and default parameters.
    ///
    /// # Panics
    /// Panics if the frame cannot be encoded or `slot` is before the first regular epoch.
    #[must_use]
    pub fn bootstrap(
        &self,
        slot: u64,
        time_ms: u64,
    ) -> (SccpLcBootstrapV1, SccpLightClientParamsV1) {
        let block = self.block(slot, (slot - 1, [0x9a; 32]), time_ms, &[]);
        let epoch = SOLANA_TESTNET.epoch_of(slot).expect("a regular epoch");
        let bootstrap = SccpLcBootstrapDataV1::SolanaTestnet(SolanaLcBootstrapV1 {
            set: self.set(epoch),
            block: self.block_proof(&block),
        });
        (
            bootstrap.to_bootstrap().expect("bootstrap frame"),
            SccpLightClientParamsV1::defaults_for(SccpNetworkV1::SolanaTestnet)
                .expect("Solana parameters"),
        )
    }
}
