//! Public synthetic Commit statements and disposable leanXMSS keys. No node state or secrets.

use fastpq_isi::keccak256::Shake256V1;
use iroha_sumeragi::{
    message::VoteKind,
    preimage::vote_preimage,
    types::{Bitmap, EpochId, Hash32, quorum},
};
use lean_xmss::{
    LeanXmssExpandedSecretKey, LeanXmssPublicKey as Key, LeanXmssSignature as Signature,
    MESSAGE_LEN, Message, PUB_KEY_SIZE, SIG_SIZE,
};
use rayon::prelude::*;

pub(crate) const MAX_QCS: usize = 256;
const RECORD_BYTES: usize = PUB_KEY_SIZE + MESSAGE_LEN + SIG_SIZE;

/// Independently supplied public inputs. A reader already knows the committee of this epoch.
#[derive(Clone)]
pub(crate) struct Batch {
    pub keys: Vec<Key>,
    pub instance: Hash32,
    pub epoch: EpochId,
    pub commits: Vec<Commit>,
}

#[derive(Clone)]
pub(crate) struct Commit {
    pub height: u64,
    pub view: u64,
    pub block: Hash32,
    pub result: Hash32,
    pub signers: Bitmap,
}

/// Synthetic fixture only. Each domain has a fixed input schema and output length.
fn derive<const N: usize>(tag: &[u8], input: &[u8]) -> [u8; N] {
    let mut hash = Shake256V1::new();
    hash.update(b"iroha/experiment/fastpq-xmss/v1/");
    hash.update(tag);
    hash.update(input);
    let mut out = [0; N];
    hash.finalize().read(&mut out);
    out
}

fn roster_context(keys: &[Key]) -> Hash32 {
    let roster: Vec<_> = keys.iter().flat_map(Key::to_bytes).collect();
    Hash32(derive(b"roster/", &roster))
}

impl Batch {
    /// Both paths independently derive their expected messages, including the exact signer order.
    pub fn schedule(&self) -> Option<Vec<Vec<(usize, Message)>>> {
        let n = self.keys.len();
        if !(4..=31).contains(&n)
            || !(n - 1).is_multiple_of(3)
            || !self.keys.windows(2).all(|pair| pair[0] < pair[1])
            || self.epoch.context != roster_context(&self.keys)
            || !(1..=MAX_QCS).contains(&self.commits.len())
        {
            return None;
        }
        let mut groups = vec![Vec::new(); n];
        for (i, commit) in self.commits.iter().enumerate() {
            if !commit.signers.is_well_formed(n)
                || commit.signers.count_ones() != quorum(n)
                || commit.height == 0
                || (i > 0 && self.commits[i - 1].height.checked_add(1) != Some(commit.height))
            {
                return None;
            }
            let preimage = vote_preimage(
                VoteKind::Commit,
                &self.instance,
                &self.epoch,
                commit.height,
                commit.view,
                &commit.block,
                &commit.result,
            );
            let message = derive(b"commit/", &preimage);
            for (j, signer) in commit.signers.ones().enumerate() {
                groups[signer as usize].push((i * quorum(n) + j, message));
            }
        }
        Some(groups)
    }

    /// Fixture generation and export share the same QC-major, then signer-major order.
    pub fn jobs(&self) -> Vec<(usize, usize, Message)> {
        let mut jobs: Vec<_> = self
            .schedule()
            .expect("well-formed fixture")
            .into_iter()
            .enumerate()
            .flat_map(|(seat, group)| {
                group
                    .into_iter()
                    .map(move |(slot, message)| (slot, seat, message))
            })
            .collect();
        jobs.sort_unstable_by_key(|job| job.0);
        jobs
    }
}

/// Derive the roster and Commit statements independently of any supplied records.
/// The seeds are public test data. Key generation does not consume signing leaves.
fn template(n: usize, count: usize) -> (Batch, Vec<LeanXmssExpandedSecretKey>) {
    assert!((4..=31).contains(&n) && (n - 1).is_multiple_of(3));
    assert!((1..=MAX_QCS).contains(&count));
    let bits = (2 * count).next_power_of_two().ilog2();
    let mut private: Vec<_> = (0..n)
        .into_par_iter()
        .map(|seat| {
            let seed = derive(b"public-test-key/", &[n as u8, bits as u8, seat as u8]);
            LeanXmssExpandedSecretKey::pruned(&seed, bits).expect("valid pruning depth")
        })
        .collect();
    private.sort_by_key(LeanXmssExpandedSecretKey::public_key);
    let keys: Vec<_> = private
        .iter()
        .map(LeanXmssExpandedSecretKey::public_key)
        .collect();
    let context = roster_context(&keys);
    let batch = Batch {
        keys,
        instance: Hash32(derive(b"instance/", b"global")),
        epoch: EpochId { epoch: 1, context },
        commits: (0..count)
            .map(|i| {
                let height = i as u64 + 1;
                let signers = Bitmap::from_indices(n, (0..quorum(n)).map(|j| ((i + j) % n) as u32))
                    .expect("distinct in-range seats");
                Commit {
                    height,
                    view: (i % 3) as u64,
                    signers,
                    block: Hash32(derive(b"block/", &height.to_be_bytes())),
                    result: Hash32(derive(b"execution/", &height.to_be_bytes())),
                }
            })
            .collect(),
    };
    (batch, private)
}

/// Odd indices leave room for a Prepare vote at each height.
fn commit_index(slot: usize, n: usize) -> u32 {
    (2 * (slot / quorum(n)) + 1) as u32
}

/// Rotating exact quorums. The same 256-QC corpus supplies all benchmark prefixes.
pub(crate) fn generate(n: usize, count: usize) -> (Batch, Vec<Signature>) {
    let (batch, private) = template(n, count);
    let signatures = batch
        .jobs()
        .into_par_iter()
        .map(|(slot, seat, message)| {
            lean_xmss::sign(&private[seat], &message, commit_index(slot, n))
        })
        .collect();
    (batch, signatures)
}

/// Import the complete binary corpus exported by `--vectors | xxd -r -p`.
/// Recreate the expected keys and statements and verify supplied signatures before timing.
pub(crate) fn from_vectors(bytes: &[u8]) -> Option<(Batch, Vec<Signature>)> {
    import(bytes, 31, MAX_QCS)
}

fn import(bytes: &[u8], n: usize, count: usize) -> Option<(Batch, Vec<Signature>)> {
    if bytes.len() != count * quorum(n) * RECORD_BYTES {
        return None;
    }
    let (batch, private) = template(n, count);
    drop(private);
    let mut signatures = Vec::with_capacity(count * quorum(n));
    for ((slot, seat, expected), record) in batch
        .jobs()
        .into_iter()
        .zip(bytes.as_chunks::<RECORD_BYTES>().0)
    {
        let (key, rest) = record.split_first_chunk::<PUB_KEY_SIZE>()?;
        let (message, sig) = rest.split_first_chunk::<MESSAGE_LEN>()?;
        let signature = Signature::from_bytes(sig.try_into().ok()?);
        if *key != batch.keys[seat].to_bytes()
            || *message != expected
            || signature.leaf_index() != commit_index(slot, n)
            || !lean_xmss::verify(&batch.keys[seat], &expected, &signature)
        {
            return None;
        }
        signatures.push(signature);
    }
    Some((batch, signatures))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_only_complete_ordered_votes_for_the_expected_fixture() {
        let (batch, signatures) = generate(4, 2);
        let mut bytes: Vec<_> = batch
            .jobs()
            .into_iter()
            .flat_map(|(slot, seat, message)| {
                batch.keys[seat]
                    .to_bytes()
                    .into_iter()
                    .chain(message)
                    .chain(signatures[slot].to_bytes())
            })
            .collect();
        let (imported, votes) = import(&bytes, 4, 2).unwrap();
        assert_eq!(batch.jobs(), imported.jobs());
        assert_eq!(signatures, votes);
        assert!(from_vectors(&bytes).is_none());
        assert!(import(&bytes[1..], 4, 2).is_none());
        bytes.push(0);
        assert!(import(&bytes, 4, 2).is_none());
        bytes.pop();
        for offset in [
            0,
            PUB_KEY_SIZE,
            PUB_KEY_SIZE + MESSAGE_LEN + 3,
            bytes.len() - 1,
        ] {
            bytes[offset] ^= 1;
            assert!(import(&bytes, 4, 2).is_none());
            bytes[offset] ^= 1;
        }
        bytes.rotate_left(RECORD_BYTES);
        assert!(import(&bytes, 4, 2).is_none());
    }
}
