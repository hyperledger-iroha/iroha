//! One validator's private XMSS signing state. No API here signs supplied
//! message bytes. Only a verified native decision can select a leaf.
//! Storage is exclusive to one installation and must never be rolled back.

use std::{fs::File, io, path::Path};

use fastpq_xmss_receiver::{
    AttestationSignature, Batch, SIG_SIZE, ValidatorKey, sign_at_index, verify_at_index,
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId,
    sumeragi_finality::{GenesisXmssRosterV1, VerifiedSumeragiBlock},
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_sumeragi::{
    message::{BlockHeader, Qc, VoteKind},
    preimage::vote_preimage,
};
use zeroize::Zeroizing;

pub(super) mod collection;

const LOCK: &str = "issuer.lock";
const RECORD: &str = "issuer.norito";
const SEED: &str = "issuer.seed";
const CACHE: &str = "public-cache.bin";
const MAX_CACHE: usize = 8 + (1 << 22) * 20;
const RECORD_LIMIT: usize = 16 * 1024;
const _: () = assert!(super::MAX_BATCH == fastpq_xmss_receiver::MAX_QCS);
const _: () = assert!(super::MAX_PROOF_BYTES == fastpq_xmss_receiver::MAX_PROOF_BYTES);

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid XMSS identity, history or signing state",
    )
}

/// Public share. The verifier recomputes its message, key and leaf independently.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::xmss::AttestationV1")]
pub struct AttestationV1 {
    /// Signed-genesis identity.
    pub network: NetworkId,
    /// Height of the committed native decision.
    pub height: u64,
    /// Native committee index. The share has no independent ordering authority.
    pub seat: u8,
    /// Exact upstream signature bytes, including the leaf index.
    pub signature: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::xmss::SigningStateV1")]
struct SigningStateV1 {
    validator: PublicKey,
    public: [u8; 40],
    depth: u32,
    network: Option<NetworkId>,
    last: u64,
    message: [u8; 40],
    // Empty with a nonzero height means interrupted after reserving that leaf.
    signature: Vec<u8>,
}

impl SigningStateV1 {
    fn read(dir: &PrivateDirectory) -> io::Result<Self> {
        if dir.read_optional(super::RETIRED, 1)?.is_some() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let bytes = dir.read(RECORD, RECORD_LIMIT)?;
        let record: Self = norito::decode_canonical(&bytes).map_err(|_| invalid())?;
        if !(2..=32).contains(&record.depth)
            || record.last == 1
            || record.last > (1u64 << (record.depth - 1))
            || (record.last == 0) != record.network.is_none()
            || (record.last == 0 && (!record.signature.is_empty() || record.message != [0; 40]))
            || (!record.signature.is_empty() && record.signature.len() != SIG_SIZE)
        {
            return Err(invalid());
        }
        Ok(record)
    }

    fn store(&self, dir: &PrivateDirectory, mode: PublishMode) -> io::Result<()> {
        let bytes = norito::encode_canonical(self).map_err(|_| invalid())?;
        if bytes.len() > RECORD_LIMIT {
            return Err(invalid());
        }
        dir.write_atomic(RECORD, &bytes, mode)?;
        dir.sync()
    }
}

/// Exclusive local signer. Do not copy a used enrollment or restore an older
/// directory. Retire the key if continuity of its private record is lost.
pub struct ValidatorV1 {
    directory: PrivateDirectory,
    owner: File,
    key: ValidatorKey,
    state: SigningStateV1,
}

impl ValidatorV1 {
    /// Allocate a fresh key before genesis. Only the returned public bytes
    /// belong in the signed registration. Never import an externally used seed.
    ///
    /// # Errors
    /// Requires a new private directory, an ML-DSA identity and a supported tree.
    pub fn enroll(path: &Path, validator: &PublicKey, depth: u32) -> io::Result<[u8; 40]> {
        Self::enroll_with_threads(path, validator, depth, 1)
    }

    /// Generate one new enrollment using at most `threads` tree builders.
    /// Only the original caller creates and publishes private custody.
    ///
    /// # Errors
    /// As for [`Self::enroll`]. Invalid worker counts are rejected before
    /// opening the directory. Worker failures prevent publication.
    pub fn enroll_with_threads(
        path: &Path,
        validator: &PublicKey,
        depth: u32,
        threads: usize,
    ) -> io::Result<[u8; 40]> {
        use fastpq_xmss_receiver::enrollment::{MAX_ENROLLMENT_THREADS, enrollment_key};

        if !(1..=MAX_ENROLLMENT_THREADS).contains(&threads)
            || !(2..=32).contains(&depth)
            || validator.try_algorithm().ok() != Some(iroha_crypto::Algorithm::MlDsa)
        {
            return Err(invalid());
        }
        let dir = PrivateDirectory::open_or_create(path)?;
        if !dir.entries(1)?.is_empty() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let owner = dir.create_lock(LOCK)?;
        iroha_fs::sync_file(&owner)?;
        owner.try_lock().map_err(io::Error::from)?;
        dir.require_same_lock(LOCK, &owner)?;
        let seed = Zeroizing::new(rand::random::<[u8; 32]>());
        let key = enrollment_key(&seed, depth, threads)?;
        let public = key.public_key().to_bytes();
        dir.write_atomic(SEED, seed.as_slice(), PublishMode::CreateNew)?;
        dir.write_atomic(CACHE, &key.cache_to_bytes(), PublishMode::CreateNew)?;
        SigningStateV1 {
            validator: validator.clone(),
            public,
            depth,
            network: None,
            last: 0,
            message: [0; 40],
            signature: Vec::new(),
        }
        .store(&dir, PublishMode::CreateNew)?;
        dir.require_same_lock(LOCK, &owner)?;
        Ok(public)
    }

    /// Reopen existing custody. Missing state is never repaired implicitly.
    ///
    /// # Errors
    /// Refuses concurrent writers, a changed validator, or mismatched key material.
    pub fn open(path: &Path, validator: &PublicKey) -> io::Result<Self> {
        Self::open_checked(path, validator, None)
    }

    // The expected root is trusted only when obtained from authenticated genesis.
    // Never use a public key stored next to the cache as its trust anchor.
    pub(super) fn open_checked(
        path: &Path,
        validator: &PublicKey,
        registered: Option<&[u8; 40]>,
    ) -> io::Result<Self> {
        let directory = PrivateDirectory::open(path)?;
        let owner = directory.open_existing_lock(LOCK)?;
        owner.try_lock().map_err(io::Error::from)?;
        directory.require_same_lock(LOCK, &owner)?;
        let state = SigningStateV1::read(&directory)?;
        if &state.validator != validator {
            return Err(invalid());
        }
        let seed = directory.read(SEED, 32)?;
        let seed = seed.as_slice().try_into().map_err(|_| invalid())?;
        let key = if let Some(registered) = registered {
            if registered != &state.public {
                return Err(invalid());
            }
            let public = fastpq_xmss_receiver::ValidatorPublic::from_bytes(registered);
            let bytes = directory.read(CACHE, MAX_CACHE)?;
            let restored =
                ValidatorKey::from_cache_bytes(seed, &public, &bytes).ok_or_else(invalid)?;
            if u64::from(*restored.leaf_indices().end()) + 1 != 1u64 << state.depth {
                return Err(invalid());
            }
            restored
        } else {
            ValidatorKey::pruned(seed, state.depth).ok_or_else(invalid)?
        };
        if key.public_key().to_bytes() != state.public {
            return Err(invalid());
        }
        directory.require_same_lock(LOCK, &owner)?;
        Ok(Self {
            directory,
            owner,
            key,
            state,
        })
    }

    /// The local public credential for comparison with the signed genesis roster.
    #[must_use]
    pub fn credential(&self) -> [u8; 40] {
        self.state.public
    }

    /// Sign one finalized Commit for this exact registered seat. Retrying the
    /// last complete operation returns its persisted bytes without signing again.
    ///
    /// # Errors
    /// Refuses another network, a missing seat, changed committee, exhausted key,
    /// a stale or ambiguous reservation and all incomplete persistence attempts.
    pub fn attest(
        &mut self,
        roster: &GenesisXmssRosterV1,
        chain: &str,
        tip: &VerifiedSumeragiBlock,
    ) -> io::Result<AttestationV1> {
        let network = roster.network_id();
        let height = tip.height();
        let epoch = &tip.commitment().schedule.current;
        let keys = roster.for_epoch(epoch).ok_or_else(invalid)?;
        let seat = epoch
            .committee
            .iter()
            .position(|m| m.validator.public_key() == &self.state.validator)
            .ok_or_else(invalid)?;
        if keys.get(seat) != Some(&self.state.public)
            || self.state.network.is_some_and(|n| n != network)
            || height < self.state.last
        {
            return Err(invalid());
        }
        let batch = prepare(roster, chain, std::slice::from_ref(tip))?;
        // Peers can retain different valid certificates of the same decision.
        // All registered seats may attest the locally finalized message. The
        // receiver still proves only the seats of its verified CommitQC.
        let (_, index, message) = batch.attestations().next().ok_or_else(invalid)?;
        if !self.key.leaf_indices().contains(&index) {
            return Err(invalid());
        }
        self.directory.require_same_lock(LOCK, &self.owner)?;
        if SigningStateV1::read(&self.directory)? != self.state {
            return Err(invalid());
        }
        let public = self.key.public_key();
        if height == self.state.last {
            if self.state.message != message {
                return Err(invalid());
            }
        } else {
            // A crash may leave the exact reserved message without a signature.
            // Never advance past it or authorize a different message at this leaf.
            if self.state.last != 0 && self.state.signature.is_empty() {
                return Err(invalid());
            }
            let mut next = self.state.clone();
            next.network = Some(network);
            next.last = height;
            next.message = message;
            next.signature.clear();
            // Commit the complete identity before entering the signing library.
            next.store(&self.directory, PublishMode::Replace)?;
            self.directory.require_same_lock(LOCK, &self.owner)?;
            self.state = next;
        }
        if self.state.signature.is_empty() {
            // Native replay has matched network, epoch, seat, height and all
            // message bytes. The pinned signer derives the same deterministic
            // randomizer from the same seed, index and message on restart.
            self.directory.sync()?;
            self.directory.require_same_lock(LOCK, &self.owner)?;
            if SigningStateV1::read(&self.directory)? != self.state {
                return Err(invalid());
            }
            let signature = sign_at_index(&self.key, &self.state.message, index);
            if signature.leaf_index() != index || !verify_at_index(&public, &message, &signature) {
                return Err(invalid());
            }
            let mut complete = self.state.clone();
            complete.signature = signature.to_bytes().to_vec();
            complete.store(&self.directory, PublishMode::Replace)?;
            self.state = complete;
        }
        let checked = decode_signature(&self.state.signature)?;
        if checked.leaf_index() != index || !verify_at_index(&public, &message, &checked) {
            return Err(invalid());
        }
        self.directory.require_same_lock(LOCK, &self.owner)?;
        Ok(AttestationV1 {
            network,
            height,
            seat: u8::try_from(seat).map_err(|_| invalid())?,
            signature: self.state.signature.clone(),
        })
    }
}

fn decode_signature(bytes: &[u8]) -> io::Result<AttestationSignature> {
    Ok(AttestationSignature::from_bytes(
        bytes.try_into().map_err(|_| invalid())?,
    ))
}

fn prepare(
    roster: &GenesisXmssRosterV1,
    chain: &str,
    tips: &[VerifiedSumeragiBlock],
) -> io::Result<Batch> {
    if tips.is_empty() || tips.len() > super::MAX_BATCH {
        return Err(invalid());
    }
    let network = roster.network_id();
    let keys = roster
        .for_epoch(&tips[0].commitment().schedule.current)
        .ok_or_else(invalid)?;
    let mut batch = Batch::new(keys).ok_or_else(invalid)?;
    for (i, tip) in tips.iter().enumerate() {
        if i == 0 {
            tip.verify_global_scope(network, chain)
                .map_err(|_| invalid())?;
        } else {
            tip.verify_immediate_global_successor_of(&tips[i - 1], network, chain)
                .map_err(|_| invalid())?;
        }
        roster
            .for_epoch(&tip.commitment().schedule.current)
            .ok_or_else(invalid)?;
        let (vote, mask) = commit(tip, keys.len())?;
        batch.push(&vote, mask).ok_or_else(invalid)?;
    }
    Ok(batch)
}

// The canonical Commit vote of this decision and the seats of the local certificate.
// Its view is the view of the block header. The block hash fixes that view, so every
// node signs one message. The view of a certificate belongs to the node that keeps it.
fn commit(tip: &VerifiedSumeragiBlock, seats: usize) -> io::Result<([u8; 165], u32)> {
    let certificate = tip.block().commit_certificate().ok_or_else(invalid)?;
    let bytes = certificate.consensus_header();
    let native: BlockHeader =
        norito::decode_canonical_for_admission(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| invalid())?;
    let bytes = certificate.commit_qc();
    let qc: Qc =
        norito::decode_canonical_for_admission(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| invalid())?;
    let view = tip.header().view_change_index();
    if native.origin_view != view
        || qc.kind != VoteKind::Commit
        || qc.height != tip.height()
        || qc.block_hash != tip.core_hash()
        || qc.result != tip.result()
        || !qc.signers.is_well_formed(seats)
    {
        return Err(invalid());
    }
    let mask = qc.signers.ones().fold(0u32, |m, i| m | (1u32 << i));
    let vote = vote_preimage(
        VoteKind::Commit,
        &qc.instance,
        &qc.epoch,
        qc.height,
        view,
        &qc.block_hash,
        &qc.result,
    );
    Ok((vote.try_into().map_err(|_| invalid())?, mask))
}

/// Verify every share against the native history, prove the exact statement and
/// publish only a locally reverified transcript. Call from the background owner,
/// never from a public request handler. The root is the local Kura store root.
///
/// # Errors
/// Refuses a gap, changed epoch, repeated or missing seat, invalid share or
/// different cached proof for the same requested native decision interval.
pub fn publish_batch(
    root: &Path,
    roster: &GenesisXmssRosterV1,
    chain: &str,
    tips: &[VerifiedSumeragiBlock],
    shares: &[AttestationV1],
) -> io::Result<()> {
    let batch = prepare(roster, chain, tips)?;
    let network = roster.network_id();
    let first = tips[0].height();
    let last = tips.last().ok_or_else(invalid)?.height();
    publish_verified(root, network, first, last, &batch, shares, None)
}

fn append_archive(
    owner: Option<&crate::kura::Kura>,
    directory: &PrivateDirectory,
    name: &str,
    bytes: &[u8],
) -> io::Result<()> {
    if let Some(kura) = owner {
        return kura.write_xmss_entry(directory, name, bytes);
    }
    // Standalone fixture publishers have no serving Kura instance.
    directory.write_atomic(name, bytes, PublishMode::CreateNew)?;
    directory.sync()
}

fn publish_verified(
    root: &Path,
    network: NetworkId,
    first: u64,
    last: u64,
    batch: &Batch,
    shares: &[AttestationV1],
    owner: Option<&crate::kura::Kura>,
) -> io::Result<()> {
    let name = super::proof_name(network, first, last)?;
    if shares.len() != batch.attestations().count() {
        return Err(invalid());
    }
    let mut ordered: Vec<_> = shares.iter().collect();
    ordered.sort_unstable_by_key(|s| (s.height, s.seat));
    let mut signatures = Vec::with_capacity(shares.len());
    for (share, (seat, index, _)) in ordered.into_iter().zip(batch.attestations()) {
        if share.network != network
            || usize::from(share.seat) != seat
            || share.height != (u64::from(index) + 1) / 2
        {
            return Err(invalid());
        }
        signatures.push(decode_signature(&share.signature)?);
    }
    if let Ok(existing) = super::read_proof(root, network, first, last) {
        return batch.verify(&existing).then_some(()).ok_or_else(invalid);
    }
    let bytes = batch.prove(&signatures).ok_or_else(invalid)?;
    if !batch.verify(&bytes) {
        return Err(invalid());
    }
    let archive = PrivateDirectory::open_or_create(&root.join(super::DIRECTORY))?;
    match append_archive(owner, &archive, &name, &bytes) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let existing = super::read_proof(root, network, first, last)?;
            if !batch.verify(&existing) {
                return Err(invalid());
            }
            archive.sync()
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::{
        authenticated_genesis, test_fixtures::NativeFinalityFixture,
    };

    #[test]
    fn restart_uses_only_the_signed_credential_and_rejects_changed_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private");
        let pair = iroha_crypto::KeyPair::from_seed(vec![77; 32], iroha_crypto::Algorithm::MlDsa);
        let pk = pair.public_key();
        for workers in [0, 65] {
            assert!(ValidatorV1::enroll_with_threads(&path, pk, 4, workers).is_err());
            assert!(!path.exists());
        }
        let key = ValidatorV1::enroll_with_threads(&path, pk, 4, 4).unwrap();
        let cached = ValidatorV1::open_checked(&path, pk, Some(&key)).unwrap();
        assert_eq!(cached.credential(), key);
        drop(cached);
        let mut other = key;
        other[0] ^= 1;
        assert!(ValidatorV1::open_checked(&path, pk, Some(&other)).is_err());
        let home = PrivateDirectory::open(&path).unwrap();
        let mut data = home.read(CACHE, MAX_CACHE).unwrap();
        *data.last_mut().unwrap() ^= 1;
        home.write_atomic(CACHE, &data, PublishMode::Replace)
            .unwrap();
        assert!(ValidatorV1::open_checked(&path, pk, Some(&key)).is_err());
    }

    #[test]
    fn restored_enrollment_is_never_implicitly_reactivated() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("blocks");
        let path = super::super::issuer_path(&store, None).unwrap();
        let pair = iroha_crypto::KeyPair::from_seed(vec![52; 32], iroha_crypto::Algorithm::MlDsa);
        let pk = pair.public_key();
        let key = ValidatorV1::enroll(&path, pk, 3).unwrap();
        assert_eq!(ValidatorV1::open(&path, pk).unwrap().credential(), key);
        super::super::retire_on_restore(&store, None).unwrap();
        super::super::retire_on_restore(&store, None).unwrap();
        assert!(ValidatorV1::open(&path, pk).is_err());
        assert!(ValidatorV1::enroll(&path, pk, 3).is_err());
    }

    #[test]
    fn signed_seats_survive_restart_and_only_the_exact_quorum_can_publish() {
        const CHAIN: &str = "xmss-issuer-test";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let initial = NativeFinalityFixture::start_mldsa_npos(CHAIN);
        let (epoch, _) = authenticated_genesis(initial.genesis())
            .unwrap()
            .into_parts();
        let seats: Vec<_> = epoch
            .committee
            .iter()
            .enumerate()
            .map(|(i, seat)| (root.join(format!("seat-{i}")), seat.validator.public_key()))
            .collect();
        let keys: Vec<_> = seats
            .iter()
            .map(|(path, pk)| {
                let key = ValidatorV1::enroll(path, pk, 3).unwrap();
                assert!(ValidatorV1::enroll(path, pk, 3).is_err());
                key
            })
            .collect();
        let mut chain = NativeFinalityFixture::start_pq_xmss_at(CHAIN, 1, &keys);
        let genesis = authenticated_genesis(chain.genesis()).unwrap();
        let roster = genesis.xmss_roster().unwrap();
        let mut reader = chain.verifier();
        let proof = chain.certify(chain.block_with_submitted_work(chain.next_header()));
        let tip = reader.verify(&proof).unwrap();
        let tips = [tip];
        let batch = prepare(roster, CHAIN, &tips).unwrap();
        let mut shares = Vec::new();
        for (i, _, _) in batch.attestations() {
            let (path, pk) = &seats[i];
            let mut signer = ValidatorV1::open(path, pk).unwrap();
            assert!(ValidatorV1::open(path, pk).is_err());
            assert!(signer.attest(roster, "wrong", &tips[0]).is_err());
            let share = signer.attest(roster, CHAIN, &tips[0]).unwrap();
            drop(signer);
            let mut restarted = ValidatorV1::open(path, pk).unwrap();
            assert!(share == restarted.attest(roster, CHAIN, &tips[0]).unwrap());
            // Simulate a stop after durable reservation, including the case
            // where deterministic signing ran but persistence did not finish.
            let mut pending = restarted.state.clone();
            pending.signature.clear();
            pending
                .store(&restarted.directory, PublishMode::Replace)
                .unwrap();
            drop(restarted);
            let mut resumed = ValidatorV1::open_checked(path, pk, Some(&keys[i])).unwrap();
            assert!(resumed.attest(roster, "wrong", &tips[0]).is_err());
            assert!(share == resumed.attest(roster, CHAIN, &tips[0]).unwrap());
            pending.message[0] ^= 1;
            pending
                .store(&resumed.directory, PublishMode::Replace)
                .unwrap();
            drop(resumed);
            let mut different = ValidatorV1::open_checked(path, pk, Some(&keys[i])).unwrap();
            assert!(different.attest(roster, CHAIN, &tips[0]).is_err());
            assert!(different.state.signature.is_empty());
            shares.push(share);
        }
        shares.reverse();
        assert!(publish_batch(root, roster, CHAIN, &tips, &shares[1..]).is_err());
        let mut invalid = shares.clone();
        invalid[0] = shares[1].clone();
        assert!(publish_batch(root, roster, CHAIN, &tips, &invalid).is_err());
        assert!(super::super::read_proof(root, roster.network_id(), 2, 2).is_err());
        publish_batch(root, roster, CHAIN, &tips, &shares).unwrap();
        let proof = super::super::read_proof(root, roster.network_id(), 2, 2).unwrap();
        assert!(batch.verify(&proof));
        assert!(super::super::read_proof(root, roster.network_id(), 2, 3).is_err());
    }
}
