//! Build a fresh leanXMSS key in bounded, independently schedulable subtrees.
//!
//! The pinned leanVM implementation exposes its cache loader, address functions,
//! hash batches and Merkle compression, but only a serial tree constructor.
//! Keep every input to the loader private to this call. In particular it must
//! never load a root supplied alongside a cache by a caller or by storage.
use std::{io, thread};

use lean_xmss::{
    LOG_LIFETIME, PUB_KEY_SIZE, SECRET_KEY_LEN, SecretKey,
    internals::{
        ADRS_SURROGATE, ADRS_WOTS_PRF, CHAIN_LEN, Digest, N, PREFIX_LEN, PUBLIC_PARAM_LEN,
        PublicParam, V, adrs, chain_adrs, key_values, node, wipe, wots_pk_adrs,
    },
};

use crate::{ValidatorKey, ValidatorPublic};

const LEVEL: usize = 10; // leanVM's persisted cache consists of level-10 nodes.
const LEAVES: usize = 1 << LEVEL;
const GROUP: usize = 32;
const CHAIN_INPUT: usize = PREFIX_LEN + N;
const SECRET_INPUT: usize = PREFIX_LEN + SECRET_KEY_LEN;
const LEAF_INPUT: usize = PREFIX_LEN + V * N;
const _: () = assert!(LEAVES.is_multiple_of(GROUP));
const _: () = assert!(CHAIN_INPUT * V >= LEAF_INPUT && LEAF_INPUT >= SECRET_INPUT);

/// Bound the scratch memory requested by an operator, independently of Rayon.
pub const MAX_ENROLLMENT_THREADS: usize = 64;

// Never resize a buffer containing secret intermediates. Reuse the same
// allocation for each small batch and wipe the full allocation on unwind.
struct Scratch {
    input: Vec<u8>,
    chains: Vec<u8>,
    digests: Vec<u8>,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        wipe(&mut self.input);
        wipe(&mut self.chains);
        wipe(&mut self.digests);
    }
}

impl Scratch {
    fn new() -> Self {
        Self {
            input: vec![0; GROUP * V * CHAIN_INPUT],
            chains: vec![0; GROUP * V * N],
            digests: vec![0; GROUP * V * keccak256::OUT_LEN],
        }
    }

    // All indices are global, including for the last subtree at depth 32.
    // The batches use the same pinned Keccak backend as leanXMSS. Only the
    // number of leaves staged together changes.
    fn leaves(&mut self, pp: &PublicParam, seed: &SecretKey, first: u32, out: &mut [Digest]) {
        let input = &mut self.input[..GROUP * SECRET_INPUT];
        let (slots, _) = input.as_chunks_mut::<SECRET_INPUT>();
        for (i, slot) in slots.iter_mut().enumerate() {
            slot[..PUBLIC_PARAM_LEN].copy_from_slice(pp);
            slot[PUBLIC_PARAM_LEN..PREFIX_LEN].copy_from_slice(&adrs(
                ADRS_WOTS_PRF,
                first + i as u32,
                0,
                0,
            ));
            slot[PREFIX_LEN..].copy_from_slice(seed);
        }
        keccak256::shake256_many(input, SECRET_INPUT, &mut self.chains, V * N);
        wipe(input);
        for step in 0..CHAIN_LEN - 1 {
            let (slots, _) = self.input.as_chunks_mut::<CHAIN_INPUT>();
            let (values, _) = self.chains.as_chunks::<N>();
            for (i, (slot, value)) in slots.iter_mut().zip(values).enumerate() {
                slot[..PUBLIC_PARAM_LEN].copy_from_slice(pp);
                slot[PUBLIC_PARAM_LEN..PREFIX_LEN].copy_from_slice(&chain_adrs(
                    first + (i / V) as u32,
                    i % V,
                    step,
                ));
                slot[PREFIX_LEN..].copy_from_slice(value);
            }
            keccak256::hash_many(&self.input, CHAIN_INPUT, &mut self.digests);
            let (chains, _) = self.chains.as_chunks_mut::<N>();
            let (digests, _) = self.digests.as_chunks::<{ keccak256::OUT_LEN }>();
            for (chain, digest) in chains.iter_mut().zip(digests) {
                chain.copy_from_slice(&digest[..N]);
            }
        }
        let input = &mut self.input[..GROUP * LEAF_INPUT];
        let (slots, _) = input.as_chunks_mut::<LEAF_INPUT>();
        let (chains, _) = self.chains.as_chunks::<{ V * N }>();
        for (i, (slot, ends)) in slots.iter_mut().zip(chains).enumerate() {
            slot[..PUBLIC_PARAM_LEN].copy_from_slice(pp);
            slot[PUBLIC_PARAM_LEN..PREFIX_LEN].copy_from_slice(&wots_pk_adrs(first + i as u32));
            slot[PREFIX_LEN..].copy_from_slice(ends);
        }
        let digests = &mut self.digests[..GROUP * keccak256::OUT_LEN];
        keccak256::hash_many(input, LEAF_INPUT, digests);
        let (digests, _) = digests.as_chunks::<{ keccak256::OUT_LEN }>();
        for (leaf, digest) in out.iter_mut().zip(digests) {
            leaf.copy_from_slice(&digest[..N]);
        }
    }
}

// Reduce a power-of-two interval, retaining the global Merkle addresses.
fn reduce(nodes: &mut [Digest], pp: &PublicParam, first_leaf: u32, mut level: usize) -> Digest {
    let mut len = nodes.len();
    while len > 1 {
        level += 1;
        let first = (u64::from(first_leaf) >> level) as u32;
        len /= 2;
        for i in 0..len {
            nodes[i] = node(
                pp,
                level,
                first + i as u32,
                &[nodes[2 * i], nodes[2 * i + 1]],
            );
        }
    }
    nodes[0]
}

fn fill(pp: &PublicParam, seed: &SecretKey, start: usize, targets: &mut [Digest]) {
    let mut work = Scratch::new();
    let mut leaves = vec![[0; N]; LEAVES];
    for (i, target) in targets.iter_mut().enumerate() {
        let first = ((start + i) * LEAVES) as u32;
        let (groups, _) = leaves.as_chunks_mut::<GROUP>();
        for (j, group) in groups.iter_mut().enumerate() {
            work.leaves(pp, seed, first + (j * GROUP) as u32, group);
        }
        *target = reduce(&mut leaves, pp, first, 0);
    }
}

/// Construct one new validator key. The result and serialized cache do not
/// depend on worker count. Never reuse an enrollment seed at a different depth.
///
/// # Errors
/// Rejects unsupported depths and worker counts, worker failures, or a cache
/// layout that the upstream signer cannot reproduce.
pub fn enrollment_key(seed: &SecretKey, depth: u32, threads: usize) -> io::Result<ValidatorKey> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    if !(2..=LOG_LIFETIME as u32).contains(&depth)
        || !(1..=MAX_ENROLLMENT_THREADS).contains(&threads)
    {
        return Err(bad());
    }
    if threads == 1 || depth as usize <= LEVEL {
        return ValidatorKey::pruned(seed, depth).ok_or_else(bad);
    }
    let last = ((1_u64 << depth) - 1) as u32;
    let (pp, mut prf) = key_values(seed, &(0..=last));
    wipe(&mut prf);
    let mut nodes = vec![[0; N]; 1 << (depth as usize - LEVEL)];
    let chunk = nodes.len().div_ceil(threads);
    thread::scope(|scope| -> io::Result<()> {
        let mut jobs = Vec::new();
        for (i, targets) in nodes.chunks_mut(chunk).enumerate() {
            let pp = &pp;
            jobs.push(
                thread::Builder::new()
                    .name("xmss-enroll".into())
                    .spawn_scoped(scope, move || fill(pp, seed, i * chunk, targets))?,
            );
        }
        for job in jobs {
            job.join()
                .map_err(|_| io::Error::other("XMSS enrollment worker failed"))?;
        }
        Ok(())
    })?;
    let mut cache = Vec::with_capacity(8 + nodes.len() * N);
    cache.extend_from_slice(&0_u32.to_le_bytes());
    cache.extend_from_slice(&last.to_le_bytes());
    cache.extend_from_slice(nodes.as_flattened());
    let mut root = reduce(&mut nodes, &pp, 0, LEVEL);
    for level in depth as usize..LOG_LIFETIME {
        let mut right = [0; N];
        keccak256::shake256(
            &[&pp, &adrs(ADRS_SURROGATE, 0, level as u32, 1), seed],
            &mut right,
        );
        root = node(&pp, level + 1, 0, &[root, right]);
    }
    let mut public = [0; PUB_KEY_SIZE];
    public[..PUBLIC_PARAM_LEN].copy_from_slice(&pp);
    public[PUBLIC_PARAM_LEN..].copy_from_slice(&root);
    ValidatorKey::from_cache_bytes(seed, &ValidatorPublic::from_bytes(&public), &cache)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
}
