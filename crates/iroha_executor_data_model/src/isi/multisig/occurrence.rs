//! Native occurrence identities, distinct from a proposal's instruction fingerprint.
use super::*;
use core::{fmt, str::FromStr};

macro_rules! occurrence_bytes {
    ($name:ident, $schema:literal, $description:literal) => {
        #[doc = $description]
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Encode,
            Decode,
            IntoSchema,
            norito::NoritoSchema,
        )]
        #[norito_schema(name = $schema)]
        #[norito(validate = "Self::checked")]
        pub struct $name([u8; 32]);
        impl $name {
            /// Borrow the exact identity bytes.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
            fn checked(self) -> Result<Self, norito::Error> {
                if self.0 == [0; 32] {
                    Err(norito::Error::Message(
                        "multisig occurrence identity must be nonzero".into(),
                    ))
                } else {
                    Ok(self)
                }
            }
        }
        impl AsRef<[u8; 32]> for $name {
            fn as_ref(&self) -> &[u8; 32] {
                &self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                for byte in self.0 {
                    write!(f, "{byte:02x}")?;
                }
                Ok(())
            }
        }
        impl FromStr for $name {
            type Err = norito::Error;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                if value.len() != 64
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(norito::Error::Message(
                        "multisig occurrence identity requires 64 lowercase hexadecimal digits"
                            .into(),
                    ));
                }
                let mut bytes = [0; 32];
                for (i, byte) in bytes.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).map_err(|_| {
                        norito::Error::Message("invalid multisig occurrence identity".into())
                    })?;
                }
                Self(bytes).checked()
            }
        }
        impl JsonSerialize for $name {
            fn json_serialize(&self, out: &mut String) {
                json::write_json_string(&self.to_string(), out);
            }
            fn json_serialize_to(
                &self,
                out: &mut dyn json::JsonWriteSink,
            ) -> Result<(), json::BoundedJsonError> {
                json::write_json_string_to(&self.to_string(), out)
            }
        }
        impl JsonDeserialize for $name {
            fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
                String::json_deserialize(parser)?
                    .parse()
                    .map_err(|error: norito::Error| json::Error::Message(error.to_string()))
            }
        }
    };
}
occurrence_bytes!(
    MultisigProposalNonce,
    "iroha_executor_data_model::isi::multisig::MultisigProposalNonce",
    "A nonzero caller nonce retained for one multisig proposal occurrence."
);
occurrence_bytes!(
    MultisigProposalId,
    "iroha_executor_data_model::isi::multisig::MultisigProposalId",
    "Native network/account/nonce identity of one multisig proposal occurrence."
);

impl MultisigProposalNonce {
    /// Validate a caller-generated nonce; zero is never a proposal occurrence.
    /// # Errors
    /// Returns an error for the all-zero nonce.
    pub fn new(bytes: [u8; 32]) -> Result<Self, norito::Error> {
        Self(bytes).checked()
    }
}

#[derive(Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::ProposalOccurrenceIdentity")]
struct ProposalIdentity {
    domain: String,
    network_id: NetworkId,
    account: AccountId,
    nonce: MultisigProposalNonce,
}
impl MultisigProposalId {
    /// Derive an occurrence from its immutable native network, account and nonce.
    /// Instructions deliberately do not enter this identity: conflicting nonce reuse
    /// must address the same ledger slot, not create another proposal.
    #[must_use]
    pub fn derive(network: &NetworkId, account: &AccountId, nonce: &MultisigProposalNonce) -> Self {
        Self(
            *HashOf::new(&ProposalIdentity {
                domain: "iroha.multisig.proposal-occurrence.v1".into(),
                network_id: *network,
                account: account.clone(),
                nonce: *nonce,
            })
            .as_ref(),
        )
    }
}

/// Application-admission bound for one framed multisig commitment preimage.
/// Native occurrence and instruction-hash algorithms retain their original bounds.
pub const MAX_MULTISIG_COMMITMENT_PREIMAGE_FRAME_BYTES: usize = 8 * 1024;

impl MultisigProposalId {
    /// Frame the exact private occurrence owner without changing its existing bare hash.
    /// The frame header is transport metadata and MUST NOT enter the occurrence hash.
    /// # Errors
    /// Returns a counting-pass size refusal before output allocation, or a native codec failure.
    pub fn derive_preimage_frame(
        network: &NetworkId,
        account: &AccountId,
        nonce: &MultisigProposalNonce,
    ) -> Result<Vec<u8>, norito::core::BoundedEncodeError> {
        let identity = ProposalIdentity {
            domain: "iroha.multisig.proposal-occurrence.v1".into(),
            network_id: *network,
            account: account.clone(),
            nonce: *nonce,
        };
        let _canonical =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::core::to_bytes_bounded(&identity, MAX_MULTISIG_COMMITMENT_PREIMAGE_FRAME_BYTES)
    }
}

/// Frame the exact Vec<InstructionBox> owner of a multisig instruction fingerprint.
/// Hash only the complete bare vector payload, not this transport frame or individual items.
/// # Errors
/// Returns a counting-pass size refusal before output allocation, or a native codec failure.
pub fn instructions_hash_preimage_frame(
    instructions: &Vec<InstructionBox>,
) -> Result<Vec<u8>, norito::core::BoundedEncodeError> {
    let _canonical = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::to_bytes_bounded::<Vec<InstructionBox>>(
        instructions,
        MAX_MULTISIG_COMMITMENT_PREIMAGE_FRAME_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])))
    }
    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }
    #[test]
    fn occurrence_identity_binds_only_original_network_account_and_nonzero_nonce() {
        let nonce = MultisigProposalNonce::new([7; 32]).unwrap();
        let id = MultisigProposalId::derive(&network(1), &account(2), &nonce);
        assert_eq!(
            id,
            MultisigProposalId::derive(&network(1), &account(2), &nonce)
        );
        assert_ne!(
            id,
            MultisigProposalId::derive(&network(3), &account(2), &nonce)
        );
        assert_ne!(
            id,
            MultisigProposalId::derive(&network(1), &account(4), &nonce)
        );
        assert_ne!(
            id,
            MultisigProposalId::derive(
                &network(1),
                &account(2),
                &MultisigProposalNonce::new([8; 32]).unwrap()
            )
        );
        assert_eq!(id.to_string().len(), 64);
        assert_eq!(id.to_string().parse::<MultisigProposalId>().unwrap(), id);
        for value in [
            String::new(),
            "0".repeat(64),
            "A".repeat(64),
            "a".repeat(63),
            "a".repeat(65),
            format!("0x{}", "a".repeat(64)),
            format!(" {}", "a".repeat(64)),
        ] {
            assert!(value.parse::<MultisigProposalNonce>().is_err(), "{value}");
            assert!(value.parse::<MultisigProposalId>().is_err(), "{value}");
        }
        assert!(MultisigProposalNonce::new([0; 32]).is_err());
    }
    #[test]
    fn occurrence_codecs_require_exact_lowercase_string_and_reject_zero_binary() {
        let nonce = MultisigProposalNonce::new([0xab; 32]).unwrap();
        let json = json::to_json(&nonce).unwrap();
        assert_eq!(json, format!("\"{}\"", "ab".repeat(32)));
        assert_eq!(
            json::from_str::<MultisigProposalNonce>(&json).unwrap(),
            nonce
        );
        assert!(json::from_str::<MultisigProposalNonce>(&json.to_uppercase()).is_err());
        assert!(json::from_str::<MultisigProposalNonce>("[1,2]").is_err());
        let bytes = norito::to_bytes(&nonce).unwrap();
        assert_eq!(
            norito::decode_from_bytes::<MultisigProposalNonce>(&bytes).unwrap(),
            nonce
        );
        // Encode a zero value only inside this type's private test module: the public constructor refuses it.
        let zero = norito::to_bytes(&MultisigProposalNonce([0; 32])).unwrap();
        assert!(norito::decode_from_bytes::<MultisigProposalNonce>(&zero).is_err());
    }
    #[test]
    fn multisig_commitment_preimages_keep_exact_bare_hash_owners() {
        let network = network(1);
        let payer = account(2);
        let nonce = MultisigProposalNonce::new([7; 32]).unwrap();
        let identity = ProposalIdentity {
            domain: "iroha.multisig.proposal-occurrence.v1".into(),
            network_id: network,
            account: payer.clone(),
            nonce,
        };
        let frame = MultisigProposalId::derive_preimage_frame(&network, &payer, &nonce).unwrap();
        assert_eq!(frame, norito::encode_canonical(&identity).unwrap());
        let view = norito::core::from_bytes_view(&frame).unwrap();
        assert_eq!(view.as_bytes(), norito::codec::encode_adaptive(&identity));
        let expected = MultisigProposalId::derive(&network, &payer, &nonce);
        assert_eq!(Hash::new(view.as_bytes()).as_ref(), expected.as_ref());
        assert_ne!(Hash::new(&frame).as_ref(), expected.as_ref());
        let cancel = |target: &[u8]| -> InstructionBox {
            iroha_data_model::isi::institutional_fee::CancelInstitutionalPaymentV1 {
                account_id: payer.clone(),
                proposal_id: Hash::new(target),
                terms_hash: Hash::new(b"terms"),
            }
            .into()
        };
        let instructions = vec![cancel(b"first"), cancel(b"second")];
        let vector = instructions_hash_preimage_frame(&instructions).unwrap();
        assert_eq!(vector, norito::encode_canonical(&instructions).unwrap());
        assert_eq!(
            norito::decode_canonical::<Vec<InstructionBox>>(&vector).unwrap(),
            instructions
        );
        let vector_view = norito::core::from_bytes_view(&vector).unwrap();
        let expected_vector = HashOf::new(&instructions);
        assert_eq!(
            vector_view.as_bytes(),
            norito::codec::encode_adaptive(&instructions)
        );
        assert_eq!(
            Hash::new(vector_view.as_bytes()).as_ref(),
            expected_vector.as_ref()
        );
        assert_ne!(Hash::new(&vector).as_ref(), expected_vector.as_ref());
        assert_ne!(
            HashOf::new(&instructions[0]).as_ref(),
            expected_vector.as_ref()
        );
        for changed in [
            vec![instructions[1].clone(), instructions[0].clone()],
            vec![instructions[0].clone()],
            vec![cancel(b"third"), instructions[1].clone()],
        ] {
            let changed_frame = instructions_hash_preimage_frame(&changed).unwrap();
            let changed_view = norito::core::from_bytes_view(&changed_frame).unwrap();
            assert_ne!(
                Hash::new(changed_view.as_bytes()).as_ref(),
                expected_vector.as_ref()
            );
        }
        let _ambient = norito::core::DecodeFlagsGuard::enter(0);
        assert_eq!(
            MultisigProposalId::derive_preimage_frame(&network, &payer, &nonce).unwrap(),
            frame
        );
        assert_eq!(
            instructions_hash_preimage_frame(&instructions).unwrap(),
            vector
        );
    }

    #[test]
    fn multisig_commitment_preimages_count_before_output_allocation() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let members = (0u16..256)
            .map(|seed| {
                let key = KeyPair::try_from_seed(seed.to_le_bytes().repeat(16), Algorithm::Ed25519)
                    .unwrap();
                MultisigMember::new(key.public_key().clone(), 1).unwrap()
            })
            .collect();
        let payer = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
        let nonce = MultisigProposalNonce::new([7; 32]).unwrap();
        assert!(
            matches!(MultisigProposalId::derive_preimage_frame(&network(1), &payer, &nonce),
            Err(norito::core::BoundedEncodeError::FrameTooLarge { encoded_bytes, max_bytes })
            if encoded_bytes > max_bytes && max_bytes == MAX_MULTISIG_COMMITMENT_PREIMAGE_FRAME_BYTES)
        );
        let instruction: InstructionBox =
            iroha_data_model::isi::institutional_fee::CancelInstitutionalPaymentV1 {
                account_id: account(2),
                proposal_id: Hash::new(b"proposal"),
                terms_hash: Hash::new(b"terms"),
            }
            .into();
        let vector = vec![instruction; 256];
        let original = norito::encode_canonical(&vector).unwrap();
        assert!(matches!(instructions_hash_preimage_frame(&vector),
            Err(norito::core::BoundedEncodeError::FrameTooLarge { encoded_bytes, max_bytes })
            if encoded_bytes == original.len() && max_bytes == MAX_MULTISIG_COMMITMENT_PREIMAGE_FRAME_BYTES));
        assert_eq!(
            HashOf::new(&vector).as_ref(),
            Hash::new(norito::core::from_bytes_view(&original).unwrap().as_bytes()).as_ref()
        );
    }
}
