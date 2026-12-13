//! Canonical Musubi software-custody subject checks, independent of Unix transport.
use super::protocol::{SignerPurposeBindingV1, SignerRoleV1, SoftwareSignerPublicBindingV1};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    account::{AccountController, AccountId},
    musubi::{MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1, MusubiProviderBundleVerificationPayloadV1},
    sorafs::pin_registry::ProviderIngestCompletionSignerPolicyV1,
};

/// The public subject pinned by a Musubi approval custody binding, with the
/// completion signer's controller already bound to its account.
pub(super) struct MusubiSubjectV1 {
    /// Provider owner; it never approves.
    pub(super) owner: AccountId,
    /// Completion-signing account whose controller quorum approves.
    pub(super) signer: AccountId,
    /// The controller of `signer`, checked to control it. Member keys, weights
    /// and the threshold are read only from this value.
    pub(super) signer_controller: AccountController,
    /// Governed completion-signer policy record.
    pub(super) policy: ProviderIngestCompletionSignerPolicyV1,
}

/// Decode and bind the complete Musubi subject of a custody purpose binding.
///
/// Each account is followed by its controller (`specs/account_id_commitment.md`
/// section 6.2): the owner's account then controller, then the completion
/// signer's. A controller is a canonical frame within
/// `MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1` that controls the account before
/// it. This reads no key material beyond public bytes, so every caller runs it
/// before any private-key operation, and its failure is the caller's existing
/// invalid-binding refusal.
pub(super) fn subject(binding: &SignerPurposeBindingV1) -> Result<MusubiSubjectV1, ()> {
    let SignerPurposeBindingV1::MusubiProviderAttestation {
        provider_owner_account_id,
        provider_owner_controller,
        completion_signer_account_id,
        completion_signer_controller,
        policy_id,
        policy_revision,
        predecessor_digest,
        policy_digest,
        ..
    } = binding
    else {
        return Err(());
    };
    if !binding.validates_role(SignerRoleV1::MusubiProviderAttestation) {
        return Err(());
    }
    let owner = decode_account(provider_owner_account_id)?;
    bind_controller(provider_owner_controller.as_ref(), &owner)?;
    let signer = decode_account(completion_signer_account_id)?;
    let signer_controller = bind_controller(completion_signer_controller.as_ref(), &signer)?;
    Ok(MusubiSubjectV1 {
        owner,
        signer,
        signer_controller,
        policy: ProviderIngestCompletionSignerPolicyV1 {
            policy_id: *policy_id,
            revision: *policy_revision,
            predecessor_digest: *predecessor_digest,
            policy_digest: *policy_digest,
        },
    })
}
fn decode_account(encoded: &[u8]) -> Result<AccountId, ()> {
    let account: AccountId = norito::decode_canonical(encoded).map_err(|_| ())?;
    if norito::encode_canonical(&account).map_err(|_| ())? != encoded {
        return Err(());
    }
    Ok(account)
}
/// The carried controller of `account`, in the section 6.2 order: a canonical
/// decode within the Musubi account bound, then `account_id()` equal to the
/// decoded (canonical) account.
fn bind_controller(encoded: &[u8], account: &AccountId) -> Result<AccountController, ()> {
    if encoded.is_empty() || encoded.len() > MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1 {
        return Err(());
    }
    let controller: AccountController = norito::decode_canonical(encoded).map_err(|_| ())?;
    if norito::encode_canonical(&controller).map_err(|_| ())? != encoded
        || !account.is_bound_to(&controller)
    {
        return Err(());
    }
    Ok(controller)
}
/// The approval weight `key` carries under a bound `controller`: 1 for the
/// single key, the member weight for a multisig member, `None` otherwise.
pub(super) fn member_weight(controller: &AccountController, key: &PublicKey) -> Option<u32> {
    match controller {
        AccountController::Single(signatory) => (signatory == key).then_some(1),
        AccountController::Multisig(policy) => policy
            .members()
            .iter()
            .find(|member| member.public_key() == key)
            .map(|member| u32::from(member.weight())),
    }
}
/// The approval threshold of a bound `controller`: 1 for a single key.
pub(super) fn approval_threshold(controller: &AccountController) -> u32 {
    match controller {
        AccountController::Single(_) => 1,
        AccountController::Multisig(policy) => u32::from(policy.threshold()),
    }
}
/// Validate the exact role and controller membership before provisioning or reopening custody.
pub(super) fn validate_key_subject(
    purpose: &SignerPurposeBindingV1,
    key: &PublicKey,
) -> Result<(), ()> {
    let subject = subject(purpose)?;
    member_weight(&subject.signer_controller, key).ok_or(())?;
    Ok(())
}
/// Derive signing bytes only from a complete validated payload, never an untyped caller digest.
pub(super) fn validated_signing_message(
    binding: &SoftwareSignerPublicBindingV1,
    encoded: &[u8],
) -> Result<Vec<u8>, ()> {
    if binding.role != SignerRoleV1::MusubiProviderAttestation {
        return Err(());
    }
    let payload: MusubiProviderBundleVerificationPayloadV1 =
        norito::decode_canonical(encoded).map_err(|_| ())?;
    payload.validate().map_err(|_| ())?;
    if norito::encode_canonical(&payload).map_err(|_| ())? != encoded {
        return Err(());
    }
    let MusubiSubjectV1 {
        owner,
        signer,
        signer_controller,
        policy,
    } = subject(&binding.purpose_binding)?;
    member_weight(&signer_controller, &binding.public_key).ok_or(())?;
    let SignerPurposeBindingV1::MusubiProviderAttestation {
        network_id,
        provider_id,
        ..
    } = &binding.purpose_binding
    else {
        return Err(());
    };
    if payload.binding.network_id.as_bytes() != network_id
        || payload.binding.provider_id.as_bytes() != provider_id
        || payload.binding.completed_by != signer
        || payload.binding.completion_authority.completion_signer != signer
        || payload.binding.completion_authority.provider_owner != owner
        || payload.binding.completion_authority.signer_policy != policy
    {
        return Err(());
    }
    Ok(payload.signing_hash().as_ref().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    use sorafs_manifest::signer::protocol::MusubiControllerFrameV1;

    fn single(seed: u8) -> (KeyPair, AccountController) {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let controller = AccountController::single(key.public_key().clone());
        (key, controller)
    }
    fn multisig(threshold: u16, members: &[(&KeyPair, u16)]) -> AccountController {
        AccountController::multisig(
            MultisigPolicy::new(
                threshold,
                members
                    .iter()
                    .map(|(key, weight)| MultisigMember::new(key.public_key().clone(), *weight))
                    .collect::<Result<_, _>>()
                    .unwrap(),
            )
            .unwrap(),
        )
    }
    fn binding(owner: &AccountController, signer: &AccountController) -> SignerPurposeBindingV1 {
        SignerPurposeBindingV1::MusubiProviderAttestation {
            network_id: [1; 32],
            provider_id: [2; 32],
            provider_owner_account_id: norito::encode_canonical(
                &owner.account_id().expect("fixture controller commits"),
            )
            .unwrap(),
            provider_owner_controller: norito::encode_canonical(owner).unwrap().into(),
            completion_signer_account_id: norito::encode_canonical(
                &signer.account_id().expect("fixture controller commits"),
            )
            .unwrap(),
            completion_signer_controller: norito::encode_canonical(signer).unwrap().into(),
            policy_id: [3; 32],
            policy_revision: 1,
            predecessor_digest: None,
            policy_digest: [4; 32],
        }
    }
    /// A 1-of-n multisig controller whose canonical frame is the first one longer than
    /// `MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1`, with that frame.
    fn controller_just_past_the_bound() -> (AccountController, Vec<u8>) {
        let mut keys = Vec::new();
        for index in 0_u16..=u16::MAX {
            let mut seed = vec![0xc5; 32];
            seed[..2].copy_from_slice(&index.to_be_bytes());
            keys.push(KeyPair::from_seed(seed, Algorithm::Ed25519));
            let members: Vec<_> = keys.iter().map(|key| (key, 1_u16)).collect();
            let controller = multisig(1, &members);
            let frame = norito::encode_canonical(&controller).unwrap();
            if frame.len() > MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1 {
                return (controller, frame);
            }
        }
        unreachable!("a policy of 65,536 members is longer than the bound")
    }
    fn append_byte(frame: &mut MusubiControllerFrameV1) {
        let mut bytes = frame.as_ref().to_vec();
        bytes.push(0);
        *frame = bytes.into();
    }
    fn controllers(
        binding: &mut SignerPurposeBindingV1,
    ) -> (&mut MusubiControllerFrameV1, &mut MusubiControllerFrameV1) {
        let SignerPurposeBindingV1::MusubiProviderAttestation {
            provider_owner_controller,
            completion_signer_controller,
            ..
        } = binding
        else {
            unreachable!()
        };
        (provider_owner_controller, completion_signer_controller)
    }

    #[test]
    fn purpose_keeps_both_canonical_accounts_and_only_completion_controller_signs() {
        let (owner_key, owner) = single(71);
        let (signer_key, signer) = single(72);
        let binding = binding(&owner, &signer);
        let bound = subject(&binding).unwrap();
        assert_eq!(
            bound.owner,
            owner.account_id().expect("fixture controller commits")
        );
        assert_eq!(
            bound.signer,
            signer.account_id().expect("fixture controller commits")
        );
        assert_eq!(bound.signer_controller, signer);
        assert_ne!(bound.owner, bound.signer);
        assert_eq!(bound.policy.revision, 1);
        assert!(validate_key_subject(&binding, signer_key.public_key()).is_ok());
        assert!(validate_key_subject(&binding, owner_key.public_key()).is_err());
        assert!(subject(&SignerPurposeBindingV1::NativeOrPromotion).is_err());
        for which in 0..4 {
            let mut changed = binding.clone();
            let SignerPurposeBindingV1::MusubiProviderAttestation {
                provider_owner_account_id,
                provider_owner_controller,
                completion_signer_account_id,
                completion_signer_controller,
                ..
            } = &mut changed
            else {
                unreachable!()
            };
            match which {
                0 => provider_owner_account_id.push(0),
                1 => append_byte(provider_owner_controller),
                2 => completion_signer_account_id.push(0),
                _ => append_byte(completion_signer_controller),
            }
            assert!(subject(&changed).is_err());
            assert!(validate_key_subject(&changed, signer_key.public_key()).is_err());
        }
    }

    #[test]
    fn forged_controller_is_refused_before_any_weight_is_read() {
        let (_, owner) = single(71);
        let (signer_key, signer) = single(72);
        let (other_key, other) = single(76);
        // A forged completion-signer controller that would give the signing key full weight:
        // a 1-of-1 multisig over the key, carried beside the real single-key account.
        let forged = multisig(1, &[(&signer_key, 1)]);
        assert_eq!(member_weight(&forged, signer_key.public_key()), Some(1));
        let mut changed = binding(&owner, &signer);
        *controllers(&mut changed).1 = norito::encode_canonical(&forged).unwrap().into();
        assert!(subject(&changed).is_err());
        assert!(validate_key_subject(&changed, signer_key.public_key()).is_err());
        // Another account's controller, well-formed and canonical, does not control the signer.
        let mut changed = binding(&owner, &signer);
        *controllers(&mut changed).1 = norito::encode_canonical(&other).unwrap().into();
        assert!(subject(&changed).is_err());
        assert!(validate_key_subject(&changed, other_key.public_key()).is_err());
        // The owner's controller is bound too, although the owner never approves.
        let mut changed = binding(&owner, &signer);
        *controllers(&mut changed).0 = norito::encode_canonical(&other).unwrap().into();
        assert!(subject(&changed).is_err());
        assert!(validate_key_subject(&changed, signer_key.public_key()).is_err());
        // Swapping the two controllers binds neither account.
        let mut changed = binding(&owner, &signer);
        let (owner_bytes, signer_bytes) = controllers(&mut changed);
        std::mem::swap(owner_bytes, signer_bytes);
        assert!(subject(&changed).is_err());
    }

    #[test]
    fn controller_checks_run_in_section_6_2_order() {
        let (_, owner) = single(71);
        let (signer_key, signer) = single(72);
        let valid = binding(&owner, &signer);
        let owner_id = owner.account_id().expect("owner commitment");
        let signer_id = signer.account_id().expect("signer commitment");
        let mut encoded = norito::encode_canonical(&signer).unwrap();
        // 1. The bound: a frame past the bound is refused although it is the canonical frame of
        //    a controller of the account named, so only the bound refuses it.
        let (oversized, oversized_frame) = controller_just_past_the_bound();
        let decoded: AccountController = norito::decode_canonical(&oversized_frame).unwrap();
        assert_eq!(norito::encode_canonical(&decoded).unwrap(), oversized_frame);
        let oversized_id = oversized.account_id().expect("oversized fixture commits");
        assert!(oversized_id.is_bound_to(&decoded));
        assert!(bind_controller(&oversized_frame, &oversized_id).is_err());
        assert!(bind_controller(&[], &signer_id).is_err());
        // 2. The canonical decode: a trailing byte is refused.
        encoded.push(0);
        assert!(bind_controller(&encoded, &signer_id).is_err());
        // 3. The binding: the exact canonical controller of another account is refused.
        assert!(bind_controller(&encoded[..encoded.len() - 1], &owner_id).is_err());
        assert_eq!(
            bind_controller(&encoded[..encoded.len() - 1], &signer_id).unwrap(),
            signer
        );
        // Weights are read only after all of that, from the bound controller.
        let bound = subject(&valid).unwrap();
        assert_eq!(
            member_weight(&bound.signer_controller, signer_key.public_key()),
            Some(1)
        );
        assert_eq!(approval_threshold(&bound.signer_controller), 1);
    }

    #[test]
    fn member_weight_and_threshold_follow_the_bound_controller() {
        let first = KeyPair::from_seed(vec![73; 32], Algorithm::Ed25519);
        let second = KeyPair::from_seed(vec![74; 32], Algorithm::Ed25519);
        let outsider = KeyPair::from_seed(vec![75; 32], Algorithm::Ed25519);
        let single = AccountController::single(first.public_key().clone());
        assert_eq!(member_weight(&single, first.public_key()), Some(1));
        assert_eq!(member_weight(&single, second.public_key()), None);
        assert_eq!(approval_threshold(&single), 1);
        let quorum = multisig(3, &[(&first, 1), (&second, 2)]);
        assert_eq!(member_weight(&quorum, first.public_key()), Some(1));
        assert_eq!(member_weight(&quorum, second.public_key()), Some(2));
        assert_eq!(member_weight(&quorum, outsider.public_key()), None);
        assert_eq!(approval_threshold(&quorum), 3);
        let owner = AccountController::single(outsider.public_key().clone());
        let bound = subject(&binding(&owner, &quorum)).unwrap();
        assert_eq!(bound.signer_controller, quorum);
        assert_eq!(
            bound.signer,
            quorum.account_id().expect("fixture controller commits")
        );
    }
}
