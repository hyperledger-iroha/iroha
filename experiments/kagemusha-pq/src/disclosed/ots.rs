//! RFC 8554 §4 LMOTS_SHA256_N32_W8 prefix authorizations for disclosed replay.
//!
//! The grant pins I and all eight K values directly. The signed prefix selects
//! q, so a peer cannot supply a replacement public key or choose the algorithm.
//! This is the one-time component alone. There is no LMS tree or HSS wrapper.
//! See <https://www.rfc-editor.org/rfc/rfc8554#section-4>.

use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

const TYPE: [u8; 4] = 4u32.to_be_bytes();
const LEAVES: usize = 8;
const N: usize = 32;
const P: usize = 34;
type Word = [u8; N];
type Row = [Word; P];

/// Typecode, randomizer C, and 34 chain values.
pub(super) const BYTES: usize = TYPE.len() + N + P * N;

// There are exactly eight positions in the roster. The caller checks the
// range before narrowing q. All integers internal to LM-OTS are big endian.
fn address(id: &[u8; 16], q: usize) -> [u8; 20] {
    let mut bytes = [0; 20];
    bytes[..16].copy_from_slice(id);
    bytes[16..].copy_from_slice(&(q as u32).to_be_bytes());
    bytes
}

// w=8 gives one full byte per digit and a checksum with no left shift.
fn digits(addr: &[u8; 20], c: &Word, msg: &[u8]) -> [u8; P] {
    let hash = Sha256::new()
        .chain_update(addr)
        .chain_update([0x81, 0x81])
        .chain_update(c)
        .chain_update(msg)
        .finalize();
    let checksum: u16 = hash.iter().map(|&x| u16::from(255 - x)).sum();
    let mut out = [0; P];
    out[..N].copy_from_slice(&hash);
    out[N..].copy_from_slice(&checksum.to_be_bytes());
    out
}

// Each chain link fits in a single padded SHA-256 block. Keep all secret
// inputs in one fixed scratch buffer and erase it when the chain ends.
fn chain(addr: &[u8; 20], i: usize, steps: std::ops::Range<u8>, input: &Word) -> Word {
    let mut block = Zeroizing::new([0; 23 + N]);
    block[..20].copy_from_slice(addr);
    block[20..22].copy_from_slice(&(i as u16).to_be_bytes());
    block[23..].copy_from_slice(input);
    for j in steps {
        block[22] = j;
        let mut next = Sha256::digest(block.as_slice());
        block[23..].copy_from_slice(&next);
        next.as_mut_slice().zeroize();
    }
    let mut out = [0; N];
    out.copy_from_slice(&block[23..]);
    out
}

// Algorithms 1 and 4b differ only in the initial values and offsets.
fn public_value(addr: &[u8; 20], values: &Row, start: &[u8; P]) -> Word {
    let mut h = Sha256::new().chain_update(addr).chain_update([0x80, 0x80]);
    for (i, x) in values.iter().enumerate() {
        h.update(chain(addr, i, start[i]..255, x));
    }
    h.finalize().into()
}

fn signature(addr: &[u8; 20], secrets: &Row, c: &Word, msg: &[u8]) -> Vec<u8> {
    let lengths = digits(addr, c, msg);
    let mut sig = Vec::with_capacity(BYTES);
    sig.extend_from_slice(&TYPE);
    sig.extend_from_slice(c);
    for (i, x) in secrets.iter().enumerate() {
        sig.extend_from_slice(&chain(addr, i, 0..lengths[i], x));
    }
    sig
}

/// In-memory one-use state. The caller retains the same instance for retries.
/// TODO: require durable rollback protection before any use beyond the study.
pub(super) struct Keys {
    id: [u8; 16],
    public: [Word; LEAVES],
    secrets: Zeroizing<Vec<Row>>,
    next: usize,
    last: Option<([u8; 48], Vec<u8>)>,
}

impl Keys {
    /// Sample the identifier and independent chain inputs directly from the OS.
    pub(super) fn generate() -> Result<Self> {
        let mut id = [0; 16];
        let mut secrets = Zeroizing::new(vec![[[0; N]; P]; LEAVES]);
        getrandom::fill(&mut id).map_err(|_| anyhow!("LM-OTS identifier entropy unavailable"))?;
        getrandom::fill(secrets.as_flattened_mut().as_flattened_mut())
            .map_err(|_| anyhow!("LM-OTS key entropy unavailable"))?;
        let mut public = [[0; N]; LEAVES];
        public.par_iter_mut().enumerate().for_each(|(q, key)| {
            *key = public_value(&address(&id, q), &secrets[q], &[0; P]);
        });
        Ok(Self {
            id,
            public,
            secrets,
            next: 0,
            last: None,
        })
    }

    /// Public identifier shared by these eight positions.
    pub(super) fn id(&self) -> [u8; 16] {
        self.id
    }

    /// Return the public values in enrollment order, including spent keys.
    pub(super) fn public_keys(&self) -> [Word; LEAVES] {
        self.public
    }

    /// Burn a pre-authorized bootstrap or load slot without producing a signature.
    pub(super) fn retire(&mut self, q: usize) -> Result<()> {
        ensure!(q == self.next && q < 2, "unexpected grant position");
        self.secrets[q].zeroize();
        self.last = None;
        self.next += 1;
        Ok(())
    }

    /// Sign the next prefix or return the cached bytes of the latest exact retry.
    pub(super) fn sign(&mut self, q: usize, msg: &[u8; 48]) -> Result<Vec<u8>> {
        ensure!(q < LEAVES, "invalid LM-OTS position");
        if q < self.next {
            let (old, sig) = self.last.as_ref().context("spent LM-OTS position")?;
            ensure!(q + 1 == self.next && old == msg, "spent LM-OTS position");
            return Ok(sig.clone());
        }
        ensure!(q == self.next, "skipped LM-OTS position");
        let mut c = [0; N];
        getrandom::fill(&mut c).map_err(|_| anyhow!("LM-OTS randomizer unavailable"))?;
        // Reserve before producing any chain outputs. Never sign twice, even
        // for the same message, since a fresh C would change the digits.
        self.last = None;
        self.next += 1;
        let sig = signature(&address(&self.id, q), &self.secrets[q], &c, msg);
        self.secrets[q].zeroize();
        self.last = Some((*msg, sig.clone()));
        Ok(sig)
    }
}

/// Authenticate the exact SHA-384 prefix digest against its enrolled K.
pub(super) fn verify(
    id: &[u8; 16],
    q: usize,
    key: &Word,
    msg: &[u8; 48],
    sig: &[u8],
) -> Result<()> {
    ensure!(q < LEAVES, "invalid LM-OTS position");
    ensure!(
        sig.len() == BYTES && sig[..4] == TYPE,
        "invalid LM-OTS encoding"
    );
    let addr = address(id, q);
    let c = sig[4..4 + N].try_into()?;
    let values = sig[4 + N..].as_chunks::<N>().0.try_into()?;
    let candidate = public_value(&addr, values, &digits(&addr, c, msg));
    ensure!(candidate == *key, "wrong LM-OTS prefix signature");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const SIZE: usize>(s: &str) -> [u8; SIZE] {
        assert_eq!(s.len(), 2 * SIZE);
        std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
    }

    #[test]
    fn rfc8554_appendix_f_case_2_final_ots() {
        // The RFC gives the second-level SEED, I, message, C and all 34 y[i].
        // Compare the digest of the entire published 1,124-byte LM-OTS field.
        // An independent hashlib replay of Appendix A and §4 also recovered K.
        let id = hex("215f83b7ccb9acbcd08db97b0d04dc2b");
        let seed = hex::<32>("a1c4696e2608035a886100d05cd99945eb3370731884a8235e2fb3d4d71f2547");
        let c = hex("0eb1ed54a2460d512388cad533138d240534e97b1e82d33bd927d201dfc24ebb");
        let msg = b"The enumeration in the Constitution, of certain rights, shall not be \
                    construed to deny or disparage others retained by the people.\n";
        let addr = address(&id, 4);
        let x: Row = std::array::from_fn(|i| {
            Sha256::new()
                .chain_update(addr)
                .chain_update((i as u16).to_be_bytes())
                .chain_update([0xff])
                .chain_update(seed)
                .finalize()
                .into()
        });
        let sig = signature(&addr, &x, &c, msg);
        assert_eq!(sig.len(), 1124);
        assert_eq!(
            Word::from(Sha256::digest(&sig)),
            hex("018b4bac63bc6986de0c1d70c802cf165e012762b4ce88ec250278699e32bfa4"),
        );
        let key = hex("72574387c2ed33dd21cae9ea60a95a1f730131979cea769bdebd3508005019b5");
        assert_eq!(public_value(&addr, &x, &[0; P]), key);
        let y: &Row = sig[36..].as_chunks::<N>().0.try_into().unwrap();
        assert_eq!(public_value(&addr, y, &digits(&addr, &c, msg)), key);
    }

    #[test]
    fn ordered_use_only_and_byte_exact_retry_through_exhaustion() -> Result<()> {
        let mut keys = Keys::generate()?;
        let id = keys.id();
        let public = keys.public_keys();
        assert!(keys.sign(1, &[0; 48]).is_err());
        for (q, key) in public.iter().enumerate() {
            let msg = [q as u8; 48];
            let sig = keys.sign(q, &msg)?;
            verify(&id, q, key, &msg, &sig)?;
            assert_eq!(keys.secrets[q], [[0; N]; P]);
            assert_eq!(keys.public_keys(), public);
            assert!(keys.sign(q, &[99; 48]).is_err());
            assert_eq!(keys.sign(q, &msg)?, sig);
            if q > 0 {
                assert!(keys.sign(q - 1, &[(q - 1) as u8; 48]).is_err());
            }
        }
        assert!(keys.sign(LEAVES, &[0; 48]).is_err());
        assert!(keys.sign(usize::MAX, &[0; 48]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_altered_signature_address_key_message_and_lengths() -> Result<()> {
        let mut keys = Keys::generate()?;
        let mut id = keys.id();
        let public = keys.public_keys();
        let msg = [9; 48];
        let mut sig = keys.sign(0, &msg)?;
        let check = |s: &[u8]| verify(&id, 0, &public[0], &msg, s);
        check(&sig)?;
        for n in [0, 3, 36, BYTES - 1] {
            assert!(check(&sig[..n]).is_err());
        }
        for i in [3, 4, 36, BYTES - 2 * N, BYTES - 1] {
            sig[i] ^= 1;
            assert!(check(&sig).is_err());
            sig[i] ^= 1;
        }
        sig.push(0);
        assert!(check(&sig).is_err());
        sig.pop();
        assert!(verify(&id, 1, &public[0], &msg, &sig).is_err());
        assert!(verify(&id, usize::MAX, &public[0], &msg, &sig).is_err());
        assert!(verify(&id, 0, &public[1], &msg, &sig).is_err());
        assert!(verify(&id, 0, &public[0], &[8; 48], &sig).is_err());
        id[0] ^= 1;
        assert!(verify(&id, 0, &public[0], &msg, &sig).is_err());
        Ok(())
    }
}
