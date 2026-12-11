//! Signer bindings of signed objects other than transactions
//! (`specs/account_id_commitment.md` section 6.2).
//!
//! An object that names an account and carries that account's signature also
//! carries the account's key, where only single-key accounts may sign, or its
//! multisig policy, where multisig accounts may sign too. Its verifier checks
//! the binding statelessly, after the class and before any signature, and
//! reports a binding failure as its own error, never as evidence of signer
//! misbehaviour.
//!
//! [`AccountId::bind_signer_key`], [`AccountId::bind_signer_witness`] and
//! [`AccountId::bind_signer_policy`] check a carried key, raw key or policy
//! against an ID. The object accessors (`SignedQuery::authority_key`,
//! `Observation::provider_key`, `MusubiNamespaceDelegationV1::signer_policy`
//! and the others of section 6.2) return the carried value only once it is
//! bound, so a caller that reads the key through them never verifies a
//! signature under an unbound key.
//!
//! Most objects carry a decoded `PublicKey`. A signed query and a sealed
//! commitment carry their key as algorithm-tagged bytes instead, because their
//! orders (sections 5.5 and 5.6) check the key's structure and binding before
//! any decoding, as a transaction does (section 5.3): their accessors return
//! an [`AuthorityWitnessRef::Single`] view, and the caller decodes it with
//! [`AuthorityWitnessRef::single_public_key`] after its own algorithm checks.
//!
//! TODO(account-id cutover): until then no object carries a key or policy: the
//! ID embeds its controller, the accessors read it from there, and only the
//! class can fail. At the cutover each object gains its section 6.2 field, its
//! accessor checks that field with `bind_signer_key`, `bind_signer_witness` or
//! `bind_signer_policy`, the three compare the commitment of the carried value
//! with the ID bytes, and a protocol ID is refused by its class.

use iroha_crypto::PublicKey;
use thiserror::Error;

use super::{
    AccountController, AccountId, AuthorityWitnessRef, MultisigPolicy, commitment::AccountClass,
};

/// Why a carried key is not the key of the single-key account an object names
/// (section 6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SignerKeyError {
    /// The named account is a multisig or protocol account, which no single
    /// key signs for.
    #[error("the account is a {} account, not a single-key account", .0.as_str())]
    NotSingleKey(AccountClass),
    /// A key carried as bytes fails its algorithm's structural envelope
    /// (`iroha_crypto::validate_public_key_structure`, section 5.7). Only
    /// [`AccountId::bind_signer_witness`] reports it.
    #[error("the signer key bytes are not a structurally valid key")]
    MalformedKey,
    /// `AccountId::new(key)` is not the named account.
    #[error("the signer key does not match the account")]
    KeyMismatch,
}

/// Why a carried multisig policy, or its absence, does not bind the account an
/// object names (section 6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SignerPolicyError {
    /// The named account is a protocol account, which never signs.
    #[error("the account is a protocol account, which never signs")]
    ProtocolAccount,
    /// A policy is carried for a single-key account, or none for a multisig
    /// account; the field is the account's class.
    #[error("the signer policy presence does not match the {} account", .0.as_str())]
    PolicyPresence(AccountClass),
    /// `AccountId::new_multisig(policy)` is not the named account.
    #[error("the signer policy does not match the account")]
    PolicyMismatch,
}

impl AccountId {
    /// `key`, if this is a single-key ID and `AccountId::new(key)` is this ID
    /// (section 6.2).
    ///
    /// A verifier that already holds a signer's key checks it with this before
    /// it verifies the signature.
    ///
    /// TODO(account-id cutover): compares the commitment of `key` with the ID
    /// bytes, and refuses a protocol ID by its class. Until then the embedded
    /// key is compared.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol ID, and
    /// [`SignerKeyError::KeyMismatch`] for any other key.
    pub fn bind_signer_key<'k>(&self, key: &'k PublicKey) -> Result<&'k PublicKey, SignerKeyError> {
        if self.embedded_signer_key()? == key {
            Ok(key)
        } else {
            Err(SignerKeyError::KeyMismatch)
        }
    }

    /// `witness`, a key carried as algorithm-tagged bytes, if this is a
    /// single-key ID and the key binds it, checked in the order of sections
    /// 5.5 and 5.6: the class, the key's structure, then the binding. No key is
    /// decoded: the caller decodes the returned view with
    /// [`AuthorityWitnessRef::single_public_key`] after its own algorithm
    /// checks.
    ///
    /// TODO(account-id cutover): the binding compares the commitment of the
    /// bytes with the ID bytes ([`AuthorityWitnessRef::binds`]), and a protocol
    /// ID is refused by its class. Until then the bytes are compared with the
    /// embedded key's.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol ID,
    /// [`SignerKeyError::MalformedKey`] for bytes that fail their algorithm's
    /// structural envelope, and [`SignerKeyError::KeyMismatch`] for a multisig
    /// witness or any other key.
    pub fn bind_signer_witness<'w>(
        &self,
        witness: AuthorityWitnessRef<'w>,
    ) -> Result<AuthorityWitnessRef<'w>, SignerKeyError> {
        let class = self.class();
        if class != AccountClass::SingleKey {
            return Err(SignerKeyError::NotSingleKey(class));
        }
        let AuthorityWitnessRef::Single { algorithm, key } = witness else {
            return Err(SignerKeyError::KeyMismatch);
        };
        iroha_crypto::validate_public_key_structure(algorithm, key)
            .map_err(|_| SignerKeyError::MalformedKey)?;
        if witness.binds(self) {
            Ok(witness)
        } else {
            Err(SignerKeyError::KeyMismatch)
        }
    }

    /// `policy`, if it binds this ID (section 6.2): absent for a single-key
    /// ID, and for a multisig ID present with `AccountId::new_multisig(policy)`
    /// equal to this ID.
    ///
    /// For a single-key ID the caller then binds each approval key with
    /// [`Self::bind_signer_key`].
    ///
    /// TODO(account-id cutover): compares the commitment of the policy with
    /// the ID bytes, and refuses a protocol ID by its class. Until then the
    /// embedded policy is compared.
    ///
    /// # Errors
    ///
    /// [`SignerPolicyError::ProtocolAccount`] for a protocol ID,
    /// [`SignerPolicyError::PolicyPresence`] when presence does not match the
    /// class, and [`SignerPolicyError::PolicyMismatch`] for a multisig ID and
    /// any other policy.
    pub fn bind_signer_policy<'p>(
        &self,
        policy: Option<&'p MultisigPolicy>,
    ) -> Result<Option<&'p MultisigPolicy>, SignerPolicyError> {
        match (self.embedded_signer_policy()?, policy) {
            (None, None) => Ok(None),
            (Some(embedded), Some(policy)) if embedded == policy => Ok(Some(policy)),
            (Some(_), Some(_)) => Err(SignerPolicyError::PolicyMismatch),
            (None, Some(_)) | (Some(_), None) => {
                Err(SignerPolicyError::PolicyPresence(self.class()))
            }
        }
    }

    /// The key embedded in a single-key ID, as the section 6.2 accessors read
    /// it until the cutover.
    ///
    /// TODO(account-id cutover): deleted with the embedded controller; each
    /// accessor then checks its carried key with [`Self::bind_signer_key`].
    pub(crate) fn embedded_signer_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.try_signatory()
            .ok_or_else(|| SignerKeyError::NotSingleKey(self.class()))
    }

    /// The key embedded in a single-key ID as algorithm-tagged bytes, checked
    /// by [`Self::bind_signer_witness`], as the raw-key accessors of section
    /// 6.2 read it until the cutover.
    ///
    /// TODO(account-id cutover): deleted with the embedded controller; each
    /// raw-key accessor then checks its carried bytes with
    /// [`Self::bind_signer_witness`].
    pub(crate) fn embedded_signer_witness(
        &self,
    ) -> Result<AuthorityWitnessRef<'_>, SignerKeyError> {
        let (algorithm, key) = self
            .embedded_signer_key()?
            .borrowed_parts()
            .map_err(|_| SignerKeyError::MalformedKey)?;
        self.bind_signer_witness(AuthorityWitnessRef::Single { algorithm, key })
    }

    /// The policy embedded in a multisig ID, and `None` for a single-key ID,
    /// as the section 6.2 accessors read it until the cutover.
    ///
    /// TODO(account-id cutover): deleted with the embedded controller; each
    /// accessor then checks its carried policy with
    /// [`Self::bind_signer_policy`]. Until then no ID is of the protocol
    /// class, so this never fails.
    pub(crate) fn embedded_signer_policy(
        &self,
    ) -> Result<Option<&MultisigPolicy>, SignerPolicyError> {
        match self.controller() {
            AccountController::Single(_) => Ok(None),
            AccountController::Multisig(policy) => Ok(Some(policy)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::MultisigMember;
    use iroha_crypto::{Algorithm, KeyPair};

    fn key(seed: u8) -> PublicKey {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    }

    fn policy(seeds: &[u8], threshold: u16) -> MultisigPolicy {
        let members = seeds
            .iter()
            .map(|seed| MultisigMember::new(key(*seed), 1).unwrap())
            .collect();
        MultisigPolicy::new(threshold, members).unwrap()
    }

    #[test]
    fn bind_signer_key_accepts_exactly_the_key_of_a_single_key_id() {
        let account = AccountId::new(key(1));
        let own = key(1);
        assert!(core::ptr::eq(account.bind_signer_key(&own).unwrap(), &own));
        assert_eq!(
            account.bind_signer_key(&key(2)),
            Err(SignerKeyError::KeyMismatch)
        );
        let secp = KeyPair::from_seed(vec![1; 32], Algorithm::Secp256k1)
            .public_key()
            .clone();
        assert_eq!(
            AccountId::new(secp.clone()).bind_signer_key(&secp),
            Ok(&secp)
        );
        assert_eq!(
            account.bind_signer_key(&secp),
            Err(SignerKeyError::KeyMismatch)
        );
        // The section 6.2 rule, `AccountId::new(key) == id`, agrees.
        for candidate in [key(1), key(2), secp] {
            assert_eq!(
                account.bind_signer_key(&candidate).is_ok(),
                AccountId::new(candidate.clone()) == account
            );
        }
    }

    #[test]
    fn bind_signer_key_refuses_a_multisig_id_even_for_a_member_key() {
        let account = AccountId::new_multisig(policy(&[1, 2], 2));
        let error = account.bind_signer_key(&key(1)).unwrap_err();
        assert_eq!(error, SignerKeyError::NotSingleKey(AccountClass::Multisig));
        assert_eq!(
            error.to_string(),
            "the account is a multisig account, not a single-key account"
        );
        assert_eq!(
            SignerKeyError::KeyMismatch.to_string(),
            "the signer key does not match the account"
        );
    }

    #[test]
    fn bind_signer_policy_follows_the_class_and_the_policy() {
        let single = AccountId::new(key(1));
        let multisig_policy = policy(&[1, 2, 3], 2);
        let multisig = AccountId::new_multisig(multisig_policy.clone());

        assert_eq!(single.bind_signer_policy(None), Ok(None));
        assert_eq!(
            single.bind_signer_policy(Some(&multisig_policy)),
            Err(SignerPolicyError::PolicyPresence(AccountClass::SingleKey))
        );
        assert_eq!(
            multisig.bind_signer_policy(None),
            Err(SignerPolicyError::PolicyPresence(AccountClass::Multisig))
        );
        assert_eq!(
            multisig.bind_signer_policy(Some(&multisig_policy)),
            Ok(Some(&multisig_policy))
        );
        for other in [policy(&[1, 2, 3], 3), policy(&[1, 2], 2)] {
            assert_eq!(
                multisig.bind_signer_policy(Some(&other)),
                Err(SignerPolicyError::PolicyMismatch)
            );
            assert_ne!(AccountId::new_multisig(other), multisig);
        }
        assert_eq!(
            SignerPolicyError::PolicyPresence(AccountClass::SingleKey).to_string(),
            "the signer policy presence does not match the single_key account"
        );
        assert_eq!(
            SignerPolicyError::ProtocolAccount.to_string(),
            "the account is a protocol account, which never signs"
        );
    }

    #[test]
    fn embedded_values_are_the_controller_of_the_id() {
        let single = AccountId::new(key(4));
        assert_eq!(single.embedded_signer_key(), Ok(&key(4)));
        assert_eq!(single.embedded_signer_policy(), Ok(None));

        let multisig_policy = policy(&[4, 5], 1);
        let multisig = AccountId::new_multisig(multisig_policy.clone());
        assert_eq!(
            multisig.embedded_signer_key(),
            Err(SignerKeyError::NotSingleKey(AccountClass::Multisig))
        );
        assert_eq!(
            multisig.embedded_signer_policy(),
            Ok(Some(&multisig_policy))
        );
    }

    #[test]
    fn bind_signer_witness_checks_class_then_structure_then_binding() {
        let account = AccountId::new(key(6));
        let own = key(6).to_bytes().1.to_vec();
        let witness = AuthorityWitnessRef::Single {
            algorithm: Algorithm::Ed25519,
            key: &own,
        };
        assert_eq!(account.bind_signer_witness(witness), Ok(witness));
        assert_eq!(
            account
                .bind_signer_witness(witness)
                .unwrap()
                .single_public_key(),
            Ok(key(6))
        );

        let other = key(7).to_bytes().1.to_vec();
        assert_eq!(
            account.bind_signer_witness(AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: &other,
            }),
            Err(SignerKeyError::KeyMismatch)
        );
        // Structure comes before binding: 31 bytes are no Ed25519 key.
        assert_eq!(
            account.bind_signer_witness(AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: &own[..31],
            }),
            Err(SignerKeyError::MalformedKey)
        );
        // The class comes first, whatever the witness.
        let multisig_policy = policy(&[6, 7], 1);
        let multisig = AccountId::new_multisig(multisig_policy.clone());
        assert_eq!(
            multisig.bind_signer_witness(AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: &own[..31],
            }),
            Err(SignerKeyError::NotSingleKey(AccountClass::Multisig))
        );
        let multisig_controller = AccountController::Multisig(multisig_policy);
        let multisig_witness =
            AuthorityWitnessRef::try_from_controller(&multisig_controller).unwrap();
        assert_eq!(
            account.bind_signer_witness(multisig_witness),
            Err(SignerKeyError::KeyMismatch)
        );
        assert_eq!(
            SignerKeyError::MalformedKey.to_string(),
            "the signer key bytes are not a structurally valid key"
        );
    }

    #[test]
    fn embedded_signer_witness_is_the_bound_raw_key_of_a_single_key_id() {
        let account = AccountId::new(key(8));
        let own = key(8).to_bytes().1.to_vec();
        let witness = account.embedded_signer_witness().unwrap();
        assert_eq!(
            witness,
            AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: &own,
            }
        );
        assert!(witness.binds(&account));
        assert_eq!(witness.single_public_key(), Ok(key(8)));
        assert_eq!(
            AccountId::new_multisig(policy(&[8, 9], 2)).embedded_signer_witness(),
            Err(SignerKeyError::NotSingleKey(AccountClass::Multisig))
        );
    }
}
