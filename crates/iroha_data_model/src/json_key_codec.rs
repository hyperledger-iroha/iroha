//! Canonical JSON object key codecs for persisted data-model identities.
use iroha_crypto::Hash;
use norito::json;
use norito::json::JsonKeyCodec;

// These keys parse their display spelling. Compound identities use the checked
// object-key visitor so account formatting can report the original refusal.
macro_rules! impl_id_key_codec {
    ($write:ident; $($ty:path),+ $(,)?) => {$(
        impl JsonKeyCodec for $ty {
            fn encode_json_key(&self, out: &mut String) {
                json::write_json_string(&self.to_string(), out);
            }

            fn encode_json_key_to(
                &self,
                out: &mut dyn json::JsonWriteSink,
            ) -> Result<(), json::BoundedJsonError> {
                json::$write(self, out)
            }

            fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
                encoded.parse::<Self>().map_err(|err| json::Error::Message(err.to_string()))
            }
        }
    )+};
}

impl_id_key_codec!(write_json_display_to;
    crate::asset::AssetDefinitionId,
    crate::nft::NftId,
    crate::role::RoleId,
    crate::trigger::TriggerId,
    crate::oracle::FeedId,
    crate::proof::ProofId,
    crate::identifier::IdentifierPolicyId,
    crate::ram_lfe::RamLfeProgramId,
    // Parliament certificate keys are available without governance instructions.
    crate::governance::types::GovernanceAttemptId,
    crate::governance::types::BallotAttemptId,
    crate::governance::types::TleKeySessionId,
    crate::governance::types::AssignmentId,
    crate::governance::anonymous_ballot::BallotScopeV1,
);
impl_id_key_codec!(write_json_object_key_to;
    crate::asset::AssetId,
    crate::isi::settlement::SettlementId,
);

// A nested key quotes the full typed JSON document. All such keys share
// writers, but only some require exact spelling or semantic validation.
macro_rules! nested_key_writers {
    () => {
        fn encode_json_key(&self, out: &mut String) {
            let mut encoded = String::new();
            json::JsonSerialize::json_serialize(self, &mut encoded);
            json::write_json_string(&encoded, out);
        }

        fn encode_json_key_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            json::write_json_value_as_string_to(self, out)
        }
    };
}

macro_rules! impl_nested_json_key_codec {
    ($($ty:path),+ $(,)?) => {$(
        impl JsonKeyCodec for $ty {
            nested_key_writers!();

            fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
                json::JsonDeserialize::json_deserialize(&mut json::Parser::new(encoded))
            }
        }
    )+};
}

impl_nested_json_key_codec!(
    crate::proof::VerifyingKeyId,
    crate::account::rekey::AccountAlias,
    crate::oracle::OracleProviderKey,
    crate::oracle::DefiOracleAttestationKey,
    crate::nexus::FeeSponsorProgramRevisionKey,
    crate::nexus::FeeSponsorEnrollmentKey,
    crate::nexus::FeeSponsorVaultKey,
    crate::nexus::FeeSponsorBudgetCounterKey,
    crate::musubi::MusubiNamespaceV1,
    crate::musubi::MusubiPackageIdV1,
    crate::musubi::MusubiPackageSelectorV1,
    crate::musubi::MusubiPackageMemberKeyV1,
    crate::musubi::MusubiMaintainerDirectoryKeyV1,
    crate::musubi::MusubiInviteIdV1,
    crate::musubi::MusubiReleaseIdV1,
    crate::musubi::ArchiveId,
    crate::musubi::MusubiArchiveLocationKeyV1,
    crate::musubi::MusubiProviderLocationKeyV1,
    crate::musubi::MusubiProviderBundleAttestationKeyV1,
    crate::musubi::MusubiAliasNameV1,
    crate::musubi::MusubiAliasHistoryKeyV1,
);

// Compare with the entire input, including any bytes left after the typed
// value. Alternate spellings must never split a single snapshot identity.
fn decode_canonical_key<T: json::JsonDeserialize + json::JsonSerialize>(
    encoded: &str,
    noncanonical: &'static str,
) -> Result<T, json::Error> {
    let key = T::json_deserialize(&mut json::Parser::new(encoded))?;
    let mut canonical = String::new();
    key.json_serialize(&mut canonical);
    if canonical != encoded {
        return Err(json::Error::Message(noncanonical.into()));
    }
    Ok(key)
}

impl JsonKeyCodec for crate::nexus::AxtHandleBudgetKey {
    nested_key_writers!();

    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        decode_canonical_key(encoded, "AXT handle budget key must use canonical JSON")
    }
}

impl JsonKeyCodec for crate::bond::BondEntitlementId {
    nested_key_writers!();

    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        decode_canonical_key(encoded, "bond entitlement key must use canonical JSON")
    }
}

// Replay ledgers also reject invalid identities after checking their spelling.
macro_rules! impl_replay_key_codec {
    ($ty:path, $name:literal) => {
        impl JsonKeyCodec for $ty {
            nested_key_writers!();

            fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
                let key: Self =
                    decode_canonical_key(encoded, concat!($name, " must use canonical JSON"))?;
                key.validate().map_err(|error| {
                    json::Error::Message(format!(concat!("invalid ", $name, ": {}"), error))
                })?;
                Ok(key)
            }
        }
    };
}

impl_replay_key_codec!(crate::nexus::AxtHandleReplayKey, "AXT handle replay key");
impl_replay_key_codec!(
    crate::nexus::AxtAnchoredSpendReplayKeyV1,
    "AXT spend nonce key"
);
impl_replay_key_codec!(
    crate::nexus::AxtSourceTransferReplayKeyV1,
    "AXT source transfer replay key"
);

// These public tuple structs have exactly the storage spelling of their field.
macro_rules! impl_newtype_key_codec {
    ($inner:ty; $($ty:path),+ $(,)?) => {$(
        impl JsonKeyCodec for $ty {
            fn encode_json_key(&self, out: &mut String) {
                self.0.encode_json_key(out);
            }

            fn encode_json_key_to(
                &self,
                out: &mut dyn json::JsonWriteSink,
            ) -> Result<(), json::BoundedJsonError> {
                self.0.encode_json_key_to(out)
            }

            fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
                <$inner as JsonKeyCodec>::decode_json_key(encoded).map(Self)
            }
        }
    )+};
}

impl_newtype_key_codec!([u8; 32];
    crate::da::types::StorageTicketId,
    crate::runtime::definition::DefinitionId,
    crate::runtime::obligation::ObligationId,
    crate::runtime::lifecycle::ChangeSetId,
    crate::sorafs::capacity::ProviderId,
    crate::sorafs::pin_registry::ReplicationOrderId,
);
impl_newtype_key_codec!(u64; crate::oracle::OracleDisputeId);

// Even when an ID has its own display prefix, its storage key is the tagged hash.
macro_rules! impl_hash_key_codec {
    ($($ty:path => $constructor:ident),+ $(,)?) => {$(
        impl JsonKeyCodec for $ty {
            fn encode_json_key(&self, out: &mut String) {
                self.as_hash().encode_json_key(out);
            }

            fn encode_json_key_to(
                &self,
                out: &mut dyn json::JsonWriteSink,
            ) -> Result<(), json::BoundedJsonError> {
                self.as_hash().encode_json_key_to(out)
            }

            fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
                Hash::decode_json_key(encoded).map(Self::$constructor)
            }
        }
    )+};
}

impl_hash_key_codec!(
    crate::escrow::EscrowId => new,
    crate::oracle::OracleChangeId => from,
    crate::nexus::UniversalAccountId => from_hash,
    crate::account::OpaqueAccountId => from,
);

impl JsonKeyCodec for crate::account::AccountId {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&self.to_string(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_object_key_to(self, out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        <Self as json::JsonObjectKeyOwned>::from_json_key_text(encoded).map_err(|error| {
            if cfg!(all(test, sumeragi_model_mutation = "DM25"))
                && matches!(
                    error,
                    json::Error::ScopedDecodeResource(_) | json::Error::DecodeResource(_)
                )
            {
                return json::Error::Message(error.to_string());
            }
            error
        })
    }
}

impl JsonKeyCodec for crate::smart_contract::ContractAlias {
    fn encode_json_key(&self, out: &mut String) {
        norito::json::write_json_string(self.as_ref(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_string_to(self.as_ref(), out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        encoded
            .parse()
            .map_err(|err: iroha_model_base::error::ParseError| {
                json::Error::Message(err.reason().into())
            })
    }
}

impl JsonKeyCodec for crate::smart_contract::ContractAddress {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(self.as_ref(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_string_to(self.as_ref(), out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        encoded
            .parse()
            .map_err(|err: crate::smart_contract::ContractAddressError| {
                json::Error::Message(err.to_string())
            })
    }
}

impl JsonKeyCodec for crate::confidential::ConfidentialParamsId {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&self.to_string(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_display_to(self, out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        encoded
            .parse::<u32>()
            .map(crate::confidential::ConfidentialParamsId::from)
            .map_err(|err| json::Error::Message(err.to_string()))
    }
}

impl JsonKeyCodec for crate::sorafs::pin_registry::ManifestAliasId {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&self.as_label(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        out.push('"')?;
        json::write_json_string_content_to(&self.namespace, out)?;
        out.push('/')?;
        json::write_json_string_content_to(&self.name, out)?;
        out.push('"')
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (namespace, name) = encoded
            .split_once('/')
            .ok_or_else(|| json::Error::Message("invalid manifest alias key".into()))?;
        Ok(Self::new(namespace.to_owned(), name.to_owned()))
    }
}

impl JsonKeyCodec for crate::nexus::FeeSponsorProgramId {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&self.to_string(), out);
    }
    fn encode_json_key_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        out.push('"')?;
        json::JsonObjectKey::visit_json_key_text_checked(&self.sponsor, |chunk| {
            json::write_json_string_content_to(chunk, out)
        })?;
        out.push('/')?;
        json::write_json_string_content_to(self.name.as_ref(), out)?;
        out.push('"')
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        encoded
            .parse::<crate::nexus::FeeSponsorProgramId>()
            .map_err(|err| json::Error::Message(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Hash, JsonKeyCodec, json};
    use crate::{
        account::AccountId,
        asset::AssetDefinitionId,
        governance::{
            anonymous_ballot::BallotScopeV1,
            types::{AssignmentId, BallotAttemptId, GovernanceAttemptId, TleKeySessionId},
        },
        musubi::{
            ArchiveId, MusubiInviteIdV1, MusubiMaintainerDirectoryKeyV1, MusubiPackageIdV1,
            MusubiPackageScopeV1, MusubiProviderBundleAttestationKeyV1,
        },
        sorafs::{capacity::ProviderId, pin_registry::ReplicationOrderId},
    };
    use iroha_crypto::{HashOf, KeyPair};
    use iroha_model_base::{
        domain::DomainId,
        topology::{DataSpaceId, LaneId},
    };

    struct CheckedKey<'a, T>(&'a T);
    impl<T: JsonKeyCodec> json::JsonSerialize for CheckedKey<'_, T> {
        fn json_serialize(&self, out: &mut String) {
            self.0.encode_json_key(out);
        }
        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            self.0.encode_json_key_to(out)
        }
    }

    #[track_caller]
    fn roundtrip_key<T: JsonKeyCodec + core::fmt::Debug + PartialEq>(key: &T) -> String {
        let value = CheckedKey(key);
        let expected = json::to_json(&value).unwrap();
        assert_eq!(
            json::to_json_bounded(&value, expected.len()).unwrap(),
            expected
        );
        for maximum in [0, 1, expected.len() - 1] {
            assert_eq!(
                json::to_json_bounded(&value, maximum),
                Err(json::BoundedJsonError::BodyTooLarge)
            );
        }
        let raw = json::from_str::<String>(&expected).expect("one quoted storage key");
        assert_eq!(&T::decode_json_key(&raw).expect("decode storage key"), key);
        raw
    }

    #[test]
    fn da_pin_keys_roundtrip_with_retained_undo() {
        use crate::da::types::StorageTicketId;
        use mv::storage::StorageReadOnly;
        let ticket = StorageTicketId::new([0xa7; 32]);
        assert_eq!(roundtrip_key(&ticket), "A7".repeat(32));
        let storage = mv::storage::Storage::<StorageTicketId, u64>::new();
        {
            let mut block = storage.block();
            block.insert(ticket, 7);
            block.commit();
        }
        let text = json::to_json(&storage).unwrap();
        let restored: mv::storage::Storage<StorageTicketId, u64> = json::from_str(&text).unwrap();
        assert_eq!(restored.view().get(&ticket), Some(&7));
        assert!(restored.block_and_revert().is_empty());
        let key = (LaneId::new(u32::MAX), u64::MAX, 0_u64);
        roundtrip_key(&key);
        assert!(StorageTicketId::decode_json_key("00").is_err());
        assert!(StorageTicketId::decode_json_key(&"zz".repeat(32)).is_err());
    }

    fn sample_owner() -> AccountId {
        let pair = KeyPair::from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519);
        AccountId::new(pair.public_key().clone())
    }

    fn sample_asset() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("bounded", "universal").unwrap(),
            "asset".parse().unwrap(),
        )
    }

    #[test]
    fn hash_wrappers_use_the_inner_hash_literal() {
        use crate::nexus::UniversalAccountId;
        let hash = Hash::new(b"bounded storage key");
        let hash_key = roundtrip_key(&hash);
        assert_eq!(roundtrip_key(&crate::escrow::EscrowId::new(hash)), hash_key);
        assert_eq!(
            roundtrip_key(&crate::account::OpaqueAccountId::from(hash)),
            hash_key
        );
        assert_eq!(
            roundtrip_key(&UniversalAccountId::from_hash(hash)),
            hash_key
        );
        assert_eq!(
            roundtrip_key(&crate::oracle::OracleChangeId(hash)),
            hash_key
        );
        assert!(matches!(
            UniversalAccountId::decode_json_key(&hash.to_string()),
            Err(json::Error::WithPos {
                msg: "invalid canonical hash key",
                ..
            })
        ));
    }

    #[test]
    fn byte_and_integer_keys_preserve_upper_hex_and_decimal_spelling() {
        use crate::runtime::{
            definition::DefinitionId, lifecycle::ChangeSetId, obligation::ObligationId,
        };

        assert_eq!(roundtrip_key(&DefinitionId([0xa1; 32])), "A1".repeat(32));
        assert_eq!(roundtrip_key(&ObligationId([0xb2; 32])), "B2".repeat(32));
        assert_eq!(roundtrip_key(&ChangeSetId([0xc3; 32])), "C3".repeat(32));
        assert_eq!(roundtrip_key(&ProviderId([0xab; 32])), "AB".repeat(32));
        assert_eq!(
            roundtrip_key(&ReplicationOrderId::new([0xcd; 32])),
            "CD".repeat(32)
        );
        assert_eq!(
            roundtrip_key(&crate::oracle::OracleDisputeId(u64::MAX)),
            u64::MAX.to_string()
        );
        roundtrip_key(&crate::confidential::ConfidentialParamsId::from(u32::MAX));
    }

    #[test]
    fn checked_storage_keys_preserve_scalar_compound_and_escaped_identity_bytes() {
        use crate::{identifier::IdentifierPolicyId, ram_lfe::RamLfeProgramId};

        let policy = "phone#retail".parse::<IdentifierPolicyId>().unwrap();
        let program = "program".parse::<RamLfeProgramId>().unwrap();
        assert_eq!(roundtrip_key(&policy), "phone#retail");
        assert_eq!(roundtrip_key(&program), "program");

        let owner = sample_owner();
        let asset = sample_asset();
        let network = crate::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"bounded storage key"),
        ));
        roundtrip_key(&asset);
        roundtrip_key(&crate::asset::AssetId::new(asset.clone(), owner.clone()));
        roundtrip_key(&crate::sorafs::pin_registry::ManifestAliasId::new(
            "quote\"\\\n",
            "unicode😀",
        ));
        roundtrip_key(&crate::proof::VerifyingKeyId::new("proof\"\\", "key\n😀"));
        roundtrip_key(&crate::account::rekey::AccountAlias::domainless(
            "alias".parse().unwrap(),
            DataSpaceId::new(7),
        ));
        roundtrip_key(
            &"bounded::universal"
                .parse::<crate::smart_contract::ContractAlias>()
                .unwrap(),
        );
        roundtrip_key(
            &crate::smart_contract::ContractAddress::derive(
                &network,
                &owner,
                7,
                DataSpaceId::new(7),
            )
            .unwrap(),
        );
        roundtrip_key(&crate::oracle::OracleProviderKey::new(
            "feed".parse().unwrap(),
            owner.clone(),
        ));
        roundtrip_key(&crate::oracle::DefiOracleAttestationKey::new(4, u64::MAX));
        roundtrip_key(&crate::bond::BondEntitlementId::new(asset, 3, owner));
    }

    #[test]
    fn fee_sponsor_program_and_nested_keys_roundtrip() {
        use crate::nexus::*;

        let owner = sample_owner();
        let asset = sample_asset();
        let program = FeeSponsorProgramId::new(owner.clone(), "fees".parse().unwrap());
        roundtrip_key(&program);
        roundtrip_key(&FeeSponsorProgramRevisionKey::new(program.clone(), 2));
        roundtrip_key(&FeeSponsorEnrollmentKey {
            program_id: program.clone(),
            beneficiary: owner,
        });
        roundtrip_key(&FeeSponsorBudgetCounterKey {
            program_id: program.clone(),
            asset_definition_id: asset.clone(),
            window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 11 }),
        });
        roundtrip_key(&FeeSponsorVaultKey {
            program_id: program,
            asset_definition_id: asset,
        });
    }

    #[test]
    fn axt_budget_and_replay_keys_roundtrip() {
        use crate::nexus::*;

        let owner = sample_owner();
        let asset = sample_asset();
        let hash = Hash::new(b"bounded storage key");
        let network = crate::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(hash));
        let incarnation = AxtAssetIncarnationV1::derive(
            &network,
            &asset,
            &HashOf::from_untyped_unchecked(hash),
            &hash,
            1,
        );
        let context = AxtHandleIssuerContextV1 {
            network_id: network,
            asset_dsid: DataSpaceId::new(7),
            asset_definition_incarnation: incarnation,
            issuer: UniversalAccountId::from_hash(hash),
            issuer_manifest_root: [6; 32],
            code_root: [7; 32],
            abi_version: 1,
            abi_hash: [8; 32],
        };
        roundtrip_key(&AxtHandleBudgetKey::from_issuer_payload_v1(
            &AssetHandleIssuerPayloadV1 {
                context,
                asset_definition_id: asset,
                scope: vec!["transfer\"\\\n".into()],
                subject: HandleSubject {
                    account: owner.to_string(),
                    origin_dsid: Some(DataSpaceId::new(7)),
                },
                budget: HandleBudget {
                    remaining: 10_u32.into(),
                    per_use: Some(1_u32.into()),
                },
                active_handle_era: 1,
                next_handle_counter: 2,
                group_binding: GroupBinding {
                    composability_group_id: vec![1, 2],
                    epoch_id: 3,
                },
                target_lane: LaneId::new(4),
                axt_binding: AxtBinding::new([9; 32]),
                manifest_view_root: [10; 32],
                expiry_slot: 20,
                max_clock_skew_ms: Some(1),
            },
        ));
        roundtrip_key(&AxtHandleReplayKey::from_parts(
            DataSpaceId::new(7),
            incarnation,
            [9; 32],
            1,
            2,
            LaneId::new(4),
        ));
        roundtrip_key(&AxtAnchoredSpendReplayKeyV1 {
            issuer_context: context,
            nonce: AxtSpendNonceV1::try_new([11; 32]).unwrap(),
        });
        roundtrip_key(&AxtSourceTransferReplayKeyV1 {
            network_id: network,
            dataspace_id: DataSpaceId::new(7),
            lane_id: LaneId::new(4),
            block_header_hash: HashOf::from_untyped_unchecked(hash),
            source_tx_index: 1,
            transcript_index: 2,
            delta_index: 3,
        });
    }

    #[test]
    fn source_coordinate_spelling_is_checked_before_replay_validation() {
        use crate::nexus::{
            AxtHandleIssuerContextV1, AxtSourceTransferReplayKeyV1,
            AxtSourceTransferReplayKeyValidationErrorV1,
        };

        let context = AxtHandleIssuerContextV1::default();
        let invalid = AxtSourceTransferReplayKeyV1 {
            network_id: context.network_id,
            dataspace_id: context.asset_dsid,
            lane_id: LaneId::new(4),
            block_header_hash: HashOf::from_untyped_unchecked(Hash::new(b"header")),
            source_tx_index: u32::MAX,
            transcript_index: 2,
            delta_index: 3,
        };
        let raw = json::to_json(&invalid).unwrap();
        let cause = AxtSourceTransferReplayKeyValidationErrorV1::TransactionIndex;
        assert!(matches!(
            AxtSourceTransferReplayKeyV1::decode_json_key(&raw),
            Err(json::Error::Message(message))
                if message == format!("invalid AXT source transfer replay key: {cause}")
        ));
        assert!(matches!(
            AxtSourceTransferReplayKeyV1::decode_json_key(&(raw + " ")),
            Err(json::Error::Message(message))
                if message == "AXT source transfer replay key must use canonical JSON"
        ));
    }

    #[track_caller]
    fn check_lower_hex_key<T: JsonKeyCodec + core::fmt::Debug + PartialEq>(
        key: &T,
        expected: &str,
    ) {
        let raw = roundtrip_key(key);
        assert_eq!(raw, expected);
        for invalid in [
            raw.to_ascii_uppercase(),
            format!("0x{raw}"),
            raw[..raw.len() - 2].to_owned(),
            format!("{raw}00"),
            "z".repeat(raw.len()),
        ] {
            assert!(T::decode_json_key(&invalid).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn governance_hash_ids_are_canonical_json_storage_keys() {
        check_lower_hex_key(&GovernanceAttemptId::new([0xab; 32]), &"ab".repeat(32));
        check_lower_hex_key(&BallotAttemptId::new([0xbc; 32]), &"bc".repeat(32));
        check_lower_hex_key(&TleKeySessionId::new([0xcd; 32]), &"cd".repeat(32));
        check_lower_hex_key(&AssignmentId::new([0xde; 32]), &"de".repeat(32));
    }

    #[test]
    fn anonymous_ballot_scopes_are_canonical_json_storage_keys() {
        check_lower_hex_key(&BallotScopeV1::new([0xef; 64]), &"ef".repeat(64));
    }

    #[test]
    fn account_storage_keys_preserve_original_refusal_fields_scope_and_retry() {
        use norito::core::{
            DecodeAttemptErrorKind, DecodeBudgetContext, DecodeResourceError,
            classify_decode_attempt,
        };
        use norito::json;
        let expected = AccountId::new(
            KeyPair::from_seed(vec![42; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let literal = expected.canonical_i105().unwrap();
        let storage = mv::storage::Storage::<AccountId, u64>::new();
        {
            let mut block = storage.block();
            block.insert(expected.clone(), 7);
            block.commit();
        }
        let wire = json::to_json(&storage).unwrap();
        let source_pointer = wire.as_ptr();
        let decode = |mode| -> Result<(), json::Error> {
            if mode == 0 {
                assert_eq!(AccountId::decode_json_key(&literal)?, expected);
            } else {
                let restored: mv::storage::Storage<AccountId, u64> = json::from_json(&wire)?;
                assert_eq!(restored.view().get(&expected), Some(&7));
            }
            Ok(())
        };
        let limits = |bytes| {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        };
        let demands = [0, 1].map(|mode| {
            let (decoded, usage) =
                norito::core::with_decode_limits_measured(limits(usize::MAX), || decode(mode));
            decoded.expect("actual reader accepts the original canonical input");
            let demand = usage.total_allocated_bytes();
            assert!(demand > 0);
            demand
        });
        let context_limit = demands
            .iter()
            .try_fold(0_usize, |sum, demand| sum.checked_add(*demand))
            .unwrap()
            .checked_mul(2)
            .unwrap();
        let pool = iroha_allocation::AllocationBudget::new(
            DecodeBudgetContext::allocation_layout().size(),
        );
        let original = DecodeBudgetContext::try_new_owned(limits(context_limit), &pool).unwrap();
        let baseline = pool.reserved_bytes();
        // This original pool owns decoder counters. Ordinary Storage/DTO graphs are
        // not claimed to have physical original-pool admission by this control.
        for (mode, demand) in demands.into_iter().enumerate() {
            let before = original.consumed_allocated_bytes();
            let mut observed = None;
            let refusal = original.with(|| norito::with_decode_limits_scope(
                limits(demand - 1), || classify_decode_attempt(|| {
                    let error = decode(mode).expect_err("one-byte-short original reader must refuse");
                    let norito::json::Error::ScopedDecodeResource(origin) = &error else {
                        panic!("AccountId storage key must retain its original scoped refusal: {error:?}");
                    };
                    observed = Some(origin.clone());
                    Err::<(), _>(error.into_core_error())
                }))).unwrap_err();
            assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
            let refusal = refusal.into_error();
            assert_eq!(
                refusal.decode_resource_error(),
                Some(DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(demand).unwrap(),
                    limit: u64::try_from(demand - 1).unwrap(),
                })
            );
            let norito::Error::ScopedDecodeResource(returned) = refusal else {
                panic!("reader must return its exact original observer");
            };
            assert_eq!(returned, observed.unwrap());
            drop(returned);
            assert_eq!(pool.reserved_bytes(), baseline);
            let after_refusal = original.consumed_allocated_bytes();
            // Outer counters debit the attempted final charge before the narrower
            // inner ceiling refuses. Retry reuses that same cumulative owner.
            assert_eq!(after_refusal - before, u64::try_from(demand).unwrap());
            original
                .with(|| decode(mode))
                .expect("same input and original context retry");
            assert_eq!(
                original.consumed_allocated_bytes() - after_refusal,
                u64::try_from(demand).unwrap()
            );
            assert_eq!(pool.reserved_bytes(), baseline);
            let (refusal, usage) =
                norito::core::with_decode_limits_measured(limits(demand - 1), || decode(mode));
            let error = refusal
                .expect_err("same input unscoped refusal")
                .into_core_error();
            assert_eq!(
                error.decode_resource_error(),
                Some(DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(demand).unwrap(),
                    limit: u64::try_from(demand - 1).unwrap(),
                })
            );
            assert!(!matches!(error, norito::Error::ScopedDecodeResource(_)));
            assert!(usage.total_allocated_bytes() < demand);
        }
        drop(original);
        assert_eq!(pool.reserved_bytes(), 0);
        let error = AccountId::decode_json_key("alice@banka.dataspace").unwrap_err();
        assert!(error.into_core_error().decode_resource_error().is_none());
        assert_eq!(wire.as_ptr(), source_pointer);
        assert_eq!(storage.view().get(&expected), Some(&7));
    }

    #[test]
    fn account_id_json_key_codec_roundtrip() {
        roundtrip_key(&sample_owner());
    }

    #[test]
    fn musubi_maintainer_directory_key_json_codec_roundtrip() {
        let key = MusubiMaintainerDirectoryKeyV1::pending(
            MusubiPackageIdV1::new(
                DataSpaceId::new(7),
                MusubiPackageScopeV1::DataspaceRoot,
                "codec".parse().expect("package name"),
            ),
            sample_owner(),
            MusubiInviteIdV1::new([0x42; 32]),
        );
        roundtrip_key(&key);
    }

    #[test]
    fn musubi_provider_bundle_attestation_key_json_codec_roundtrip() {
        let key = MusubiProviderBundleAttestationKeyV1 {
            archive_id: ArchiveId::new([0x41; 32]),
            replication_order: ReplicationOrderId::new([0x42; 32]),
            provider_id: ProviderId::new([0x43; 32]),
        };
        let raw_key = roundtrip_key(&key);
        let with_unknown_field = raw_key
            .strip_suffix('}')
            .expect("structural Musubi key is a JSON object")
            .to_owned()
            + ",\"unexpected\":true}";
        assert!(
            MusubiProviderBundleAttestationKeyV1::decode_json_key(&with_unknown_field).is_err(),
            "provider attestation key must reject unknown fields"
        );
    }

    #[test]
    fn account_id_json_key_codec_rejects_domain_suffix_literal() {
        let err = crate::account::AccountId::decode_json_key("alice@banka.dataspace")
            .expect_err("domain suffix literal must be rejected");
        assert!(
            matches!(
                &err,
                norito::json::Error::WithPos {
                    msg: "invalid I105 account identifier",
                    byte: 0,
                    line: 1,
                    col: 1,
                }
            ),
            "unexpected error: {err}"
        );
        assert!(!err.is_decode_resource_limit());
    }
}
