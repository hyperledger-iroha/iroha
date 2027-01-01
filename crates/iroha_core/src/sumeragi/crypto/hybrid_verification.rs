//! Native verification backend for an independently admitted paired height.
//! The caller must authenticate both keys in each seat. This adapter never
//! infers the active suite or a roster association from received signatures.

use super::{Algorithm, BlsCrypto, IrohaPublicKey, PublicKey};

impl iroha_sumeragi::pq::PqCrypto for BlsCrypto {
    fn verify_pq(
        &self,
        key: &iroha_sumeragi::pq::PqPublicKey,
        msg: &[u8],
        sig: &iroha_sumeragi::pq::PqSignature,
    ) -> bool {
        key.as_bytes().len() == iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
            && IrohaPublicKey::from_bytes(Algorithm::MlDsa, key.as_bytes())
                .is_ok_and(|public| iroha_crypto::mldsa_consensus::verify(&public, msg, &sig.0))
    }
}

impl iroha_sumeragi::pq::HybridCrypto for BlsCrypto {
    fn admitted_keys(&self, bls: &PublicKey, pq: &iroha_sumeragi::pq::PqPublicKey) -> bool {
        !bls.is_mldsa()
            && self.is_admitted(bls)
            && pq.as_bytes().len() == iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
            && IrohaPublicKey::from_bytes(Algorithm::MlDsa, pq.as_bytes()).is_ok()
    }
}
