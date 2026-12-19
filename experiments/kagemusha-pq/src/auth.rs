//! Ephemeral software authentication for the isolated KAGEMUSHA PQ experiment.
//!
//! Pure ML-DSA-65 signs a 48-byte application digest with an empty ML-DSA context.
//! The caller supplies the canonical fields and independently authenticates the signer.

use anyhow::{Result, anyhow, ensure};
use ml_dsa::{
    EncodedVerifyingKey, MlDsa65, Seed, Signature, Signer, SigningKey, Verifier, VerifyingKey,
};
use sha2::{Digest, Sha384};
use zeroize::Zeroizing;

/// Operation authenticated by the signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    /// Issuer authorizes an initial balance.
    Grant,
    /// Recipient requests a payment.
    Request,
    /// Payer authorizes the debit.
    Payment,
    /// Recipient acknowledges the credit.
    Credit,
    /// Holder requests redemption.
    Redemption,
    /// Sign one recursively committed state head.
    Head,
}

/// Hash the suite and role labels, then the field count and length-prefixed fields.
/// All counts and byte lengths are unsigned 64-bit big-endian integers.
fn digest(domain: Domain, parts: &[&[u8]]) -> [u8; 48] {
    let role: &[u8] = match domain {
        Domain::Grant => b"GRANT\0",
        Domain::Request => b"REQUEST\0",
        Domain::Payment => b"PAYMENT\0",
        Domain::Credit => b"CREDIT\0",
        Domain::Redemption => b"REDEMPTION\0",
        Domain::Head => b"HEAD\0",
    };
    let mut hash = Sha384::new();
    hash.update(b"IROHA-KAGEMUSHA-PQ-MLDSA65-SHA384-V1\0");
    hash.update(role);
    hash.update((parts.len() as u64).to_be_bytes());
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

/// In-memory software signer. The ML-DSA zeroize feature clears the key on drop.
pub struct Key(SigningKey<MlDsa65>);

impl Key {
    /// Generate a fresh key from operating system entropy.
    pub fn generate() -> Result<Self> {
        let mut seed = Zeroizing::new(Seed::default());
        getrandom::fill(seed.as_mut_slice()).map_err(|_| anyhow!("ML-DSA entropy unavailable"))?;
        Ok(Self(SigningKey::from_seed(&seed)))
    }

    /// Return the raw ML-DSA-65 verification key.
    pub fn public_key(&self) -> [u8; 1952] {
        let public: &VerifyingKey<MlDsa65> = self.0.as_ref();
        public.encode().into()
    }

    /// Sign a domain-separated digest using deterministic ML-DSA-65.
    pub(crate) fn sign(&self, domain: Domain, parts: &[&[u8]]) -> Result<Vec<u8>> {
        let signature = self
            .0
            .try_sign(&digest(domain, parts))
            .map_err(|_| anyhow!("ML-DSA signing failed"))?;
        Ok(signature.encode().to_vec())
    }
}

/// Verify one signature against an independently selected public key and exact fields.
pub fn verify(key: &[u8], domain: Domain, parts: &[&[u8]], signature: &[u8]) -> Result<()> {
    let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(key)
        .map_err(|_| anyhow!("invalid ML-DSA-65 key length"))?;
    ensure!(key.iter().any(|&byte| byte != 0), "empty ML-DSA key");
    let parsed = Signature::<MlDsa65>::try_from(signature)
        .map_err(|_| anyhow!("invalid ML-DSA-65 signature encoding"))?;
    ensure!(
        parsed.encode().as_slice() == signature,
        "noncanonical ML-DSA signature"
    );
    let public = VerifyingKey::<MlDsa65>::decode(&encoded);
    ensure!(public.encode() == encoded, "noncanonical ML-DSA key");
    public
        .verify(&digest(domain, parts), &parsed)
        .map_err(|_| anyhow!("ML-DSA authentication failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_matches_independent_sha384_vector() {
        // Python hashlib.sha384 with struct.pack(">Q", n) for each count and size.
        assert_eq!(
            digest(Domain::Payment, &[b"abc", b"", b"\0"]),
            [
                0x0a, 0x1b, 0xc9, 0xba, 0xdb, 0xa9, 0x7e, 0xc6, 0xa2, 0xdc, 0x22, 0xfb, 0x26, 0x9c,
                0x0c, 0x83, 0xfb, 0x9a, 0xc3, 0xc5, 0x7d, 0x6c, 0x0e, 0x7a, 0xf0, 0x51, 0xb1, 0xc6,
                0xda, 0xe0, 0xff, 0xbf, 0xdf, 0xe0, 0x61, 0x4e, 0x35, 0xa0, 0xde, 0x3d, 0x7e, 0xcd,
                0x12, 0x5c, 0x87, 0x15, 0xc2, 0xfe,
            ]
        );
        assert_ne!(digest(Domain::Grant, &[]), digest(Domain::Grant, &[b""]));
    }

    #[test]
    fn each_operation_authenticates_only_its_own_role() -> Result<()> {
        let key = Key::generate()?;
        let public = key.public_key();
        let roles = [
            Domain::Grant,
            Domain::Request,
            Domain::Payment,
            Domain::Credit,
            Domain::Redemption,
            Domain::Head,
        ];
        let fields: &[&[u8]] = &[b"serial", b"balance"];
        for role in roles {
            let signature = key.sign(role, fields)?;
            assert_eq!(signature.len(), 3309);
            verify(&public, role, fields, &signature)?;
            for other in roles {
                if role != other {
                    assert!(verify(&public, other, fields, &signature).is_err());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn signer_field_boundaries_order_and_contents_are_bound() -> Result<()> {
        let key = Key::generate()?;
        let public = key.public_key();
        let role = Domain::Payment;
        let fields: &[&[u8]] = &[b"a", b"bc"];
        let signature = key.sign(role, fields)?;
        let other = Key::generate()?.public_key();
        assert_ne!(public, other);
        assert!(verify(&other, role, fields, &signature).is_err());
        let changed: &[&[&[u8]]] = &[
            &[b"ab", b"c"],
            &[b"abc"],
            &[b"a", b"", b"bc"],
            &[b"bc", b"a"],
            &[b"a", b"bd"],
        ];
        for parts in changed {
            assert!(verify(&public, role, parts, &signature).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_wrong_lengths_bad_hint_and_changed_challenge() -> Result<()> {
        let key = Key::generate()?;
        let public = key.public_key();
        let role = Domain::Grant;
        let fields: &[&[u8]] = &[b"grant"];
        let mut signature = key.sign(role, fields)?;
        assert!(verify(&[0; 1952], role, fields, &signature).is_err());
        assert!(verify(&public[..1951], role, fields, &signature).is_err());
        let mut long_key = public.to_vec();
        long_key.push(0);
        assert!(verify(&long_key, role, fields, &signature).is_err());
        assert!(verify(&public, role, fields, &signature[..3308]).is_err());
        signature.push(0);
        assert!(verify(&public, role, fields, &signature).is_err());
        signature.pop();
        signature[0] ^= 1;
        assert!(verify(&public, role, fields, &signature).is_err());
        signature[0] ^= 1;
        // The final hint count cannot exceed the ML-DSA-65 limit of 55.
        signature[3308] = 56;
        assert!(verify(&public, role, fields, &signature).is_err());
        Ok(())
    }
}
