//! One-use evidence for the second item of a signed, live two-item batch.
//! No state path, metadata, caller-provided bytes or balance is a deposit.

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId},
    isi::TransferBox,
    smart_contract::entrypoint::{
        EntrypointReturnRecordV1, EntrypointValueAtomV1 as Atom, EntrypointValueKindV1 as Kind,
        EntrypointValueTypeNodeV1 as Node, EntrypointValueTypeV1, entrypoint_return_schema_hash_v1,
    },
    transaction::{
        Executable, ExecutableBatchItem as Item, SignedTransaction, TransactionEntrypoint,
        executable::ContractInvocation,
    },
};
use iroha_primitives::{numeric::Quantity, numeric_abi::QuantityValueV1};
use ivm_abi::{
    VMError, VmTrap,
    codec::encode_canonical_norito,
    pointer_abi::{PointerType, encode_tlv},
};

/// This name is never resolved through the configurable public input registry.
pub(crate) const INPUT: &str = "signed_vault_deposit_v1";

/// The actual outer entry selected by the ledger, independent of the guest.
pub(super) struct NetworkEntry<'a> {
    pub(super) network_id: &'a NetworkId,
    pub(super) entrypoint_hash: Option<HashOf<TransactionEntrypoint>>,
    pub(super) call_hash: Option<Hash>,
    pub(super) transaction_hash: Option<HashOf<SignedTransaction>>,
    pub(super) ordinal: Option<u64>,
}

/// Owned by a single resolved root invocation. Never cloned into a child frame.
#[derive(Debug)]
pub(crate) struct SignedVaultDeposit {
    definition: AssetDefinitionId,
    amount: Quantity,
}

impl SignedVaultDeposit {
    /// Only the live batch dispatcher, after item zero succeeded, can supply
    /// the original second item and its independently resolved subject.
    pub(super) fn after_transfer(
        entry: NetworkEntry<'_>,
        signed: &SignedTransaction,
        authority: &AccountId,
        index: usize,
        call: &ContractInvocation,
        subject: &AccountId,
        resolve_scope: impl FnOnce(&AssetDefinitionId) -> Option<AssetBalanceScope>,
    ) -> Option<Self> {
        let Executable::Batch(items) = signed.instructions() else {
            return None;
        };
        let [Item::Instruction(instruction), Item::ContractCall(original)] = items.as_ref() else {
            return None;
        };
        if index != 1
            || !core::ptr::eq(call, original)
            || signed.authority() != authority
            || authority == subject
            || signed.network_id() != Some(entry.network_id)
            || entry
                .ordinal
                .and_then(|ordinal| u32::try_from(ordinal).ok())
                .is_none()
        {
            return None;
        }
        let TransferBox::Asset(transfer) = instruction.as_any().downcast_ref::<TransferBox>()?
        else {
            return None;
        };
        if transfer.source().account() != authority
            || transfer.source().scope() != &AssetBalanceScope::Global
            || transfer.destination() != subject
            || transfer.object().is_zero()
            // A nominally global input can resolve to a restricted bucket.
            // Require both the signed scope and the ledger scope to be global.
            || resolve_scope(transfer.source().definition()) != Some(AssetBalanceScope::Global)
        {
            return None;
        }
        let identity = signed.hash_as_entrypoint();
        if entry.entrypoint_hash != Some(identity)
            || entry.call_hash != Some(Hash::from(identity))
            || entry.transaction_hash != Some(signed.hash())
        {
            return None;
        }
        Some(Self {
            definition: transfer.source().definition().clone(),
            amount: transfer.object().clone(),
        })
    }

    /// Read once, exclusively from the original root. A child cannot consume
    /// its parent's slot. Any failure while encoding aborts the invocation.
    pub(crate) fn consume(slot: &mut Option<Self>, depth: usize) -> Result<Vec<u8>, VMError> {
        if depth != 0 {
            return Err(VMError::Trap(VmTrap::PermissionDenied));
        }
        let receipt = slot.take().ok_or(VMError::Trap(VmTrap::PermissionDenied))?;
        // Exactly codec::encode(value: (AssetDefinitionId, quantity)).
        // The schema hash commits to the canonical framed type tree. Each
        // pointer atom contains the complete inner TLV, including its hash.
        let schema = EntrypointValueTypeV1 {
            nodes: vec![
                Node::Tuple(2),
                Node::Leaf(Kind::AssetDefinitionId),
                Node::Leaf(Kind::Quantity),
            ],
        };
        let asset = encode_canonical_norito(&receipt.definition)?;
        let quantity = QuantityValueV1::new(receipt.amount)
            .encode_frame()
            .map_err(|_| VMError::Trap(VmTrap::NoritoInvalid))?;
        let record = EntrypointReturnRecordV1 {
            schema_hash: entrypoint_return_schema_hash_v1(&encode_canonical_norito(&schema)?),
            atoms: vec![
                Atom::Pointer(encode_tlv(PointerType::AssetDefinitionId, &asset)?),
                Atom::Pointer(encode_tlv(PointerType::Quantity, &quantity)?),
            ],
        };
        encode_tlv(PointerType::Blob, &encode_canonical_norito(&record)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        asset::AssetId,
        isi::Transfer,
        smart_contract::ContractAddress,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
    use ivm_abi::pointer_abi::validate_tlv_bytes;

    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed; 32])))
    }

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
    }

    fn account(seed: u8) -> AccountId {
        AccountId::new(key(seed).public_key().clone())
    }

    fn asset(name: &str) -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("fixture", "universal").unwrap(),
            name.parse().unwrap(),
        )
    }

    fn call() -> ContractInvocation {
        ContractInvocation {
            contract_address: ContractAddress::derive(
                &network(4),
                &account(2),
                7,
                DataSpaceId::UNIVERSAL,
            )
            .unwrap(),
            expected_code_hash: Hash::new(b"fixture"),
            entrypoint: "deposit".into(),
            arguments: None,
        }
    }

    fn payment(payer: u8, vault: u8, amount: u32, scope: AssetBalanceScope) -> Item {
        let source = AssetId::with_scope(asset("coin"), account(payer), scope);
        Item::Instruction(Transfer::asset_quantity(source, amount, account(vault)).into())
    }

    fn signed(executable: Executable) -> SignedTransaction {
        TransactionBuilder::new(
            network(4),
            account(1),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(100_000)),
        )
        .with_executable(executable)
        .sign(key(1).private_key())
    }

    fn context(tx: &SignedTransaction) -> NetworkEntry<'_> {
        NetworkEntry {
            network_id: tx.network_id().unwrap(),
            entrypoint_hash: Some(tx.hash_as_entrypoint()),
            call_hash: Some(Hash::from(tx.hash_as_entrypoint())),
            transaction_hash: Some(tx.hash()),
            ordinal: Some(7),
        }
    }

    fn second(tx: &SignedTransaction) -> &ContractInvocation {
        let Executable::Batch(items) = tx.instructions() else {
            panic!("batch")
        };
        let Item::ContractCall(call) = &items[1] else {
            panic!("call")
        };
        call
    }

    fn apply(tx: &SignedTransaction, subject: u8) -> Option<SignedVaultDeposit> {
        SignedVaultDeposit::after_transfer(
            context(tx),
            tx,
            &account(1),
            1,
            second(tx),
            &account(subject),
            |_| Some(AssetBalanceScope::Global),
        )
    }

    #[test]
    fn exact_signed_deposit_returns_one_typed_tuple_on_the_root_only() {
        assert_eq!(INPUT, "signed_vault_deposit_v1");
        let tx = signed(Executable::Batch(
            vec![
                payment(1, 2, 42, AssetBalanceScope::Global),
                Item::ContractCall(call()),
            ]
            .into(),
        ));
        let mut slot = apply(&tx, 2);
        assert!(SignedVaultDeposit::consume(&mut slot, 1).is_err());
        let blob = SignedVaultDeposit::consume(&mut slot, 0).unwrap();
        assert!(SignedVaultDeposit::consume(&mut slot, 0).is_err());
        let blob = validate_tlv_bytes(&blob).unwrap();
        assert_eq!(blob.type_id, PointerType::Blob);
        let record = norito::decode_canonical::<EntrypointReturnRecordV1>(blob.payload).unwrap();
        let schema = EntrypointValueTypeV1 {
            nodes: vec![
                Node::Tuple(2),
                Node::Leaf(Kind::AssetDefinitionId),
                Node::Leaf(Kind::Quantity),
            ],
        };
        assert!(schema.validate_atoms(&record.atoms));
        assert_eq!(
            record.schema_hash,
            entrypoint_return_schema_hash_v1(&norito::encode_canonical(&schema).unwrap())
        );
        let [Atom::Pointer(definition), Atom::Pointer(quantity)] = record.atoms.as_slice() else {
            panic!("expected two complete pointer atoms");
        };
        let definition = validate_tlv_bytes(definition).unwrap();
        let quantity = validate_tlv_bytes(quantity).unwrap();
        assert_eq!(definition.type_id, PointerType::AssetDefinitionId);
        assert_eq!(quantity.type_id, PointerType::Quantity);
        assert_eq!(
            norito::decode_canonical::<AssetDefinitionId>(definition.payload).unwrap(),
            asset("coin")
        );
        assert_eq!(
            QuantityValueV1::decode_frame(quantity.payload)
                .unwrap()
                .into_quantity(),
            Quantity::from(42_u32)
        );
    }

    #[test]
    fn no_receipt_for_other_sources_destinations_amounts_or_scopes() {
        use AssetBalanceScope::{Dataspace, Global};
        for (first, subject) in [
            (payment(3, 2, 42, Global), 2),
            (payment(1, 3, 42, Global), 2),
            (payment(1, 1, 42, Global), 1),
            (payment(1, 2, 0, Global), 2),
            (payment(1, 2, 42, Dataspace(DataSpaceId::new(5))), 2),
            (
                Item::Instruction(
                    Transfer::asset_definition(account(1), asset("coin"), account(2)).into(),
                ),
                2,
            ),
            (Item::ContractCall(call()), 2),
        ] {
            let tx = signed(Executable::Batch(
                vec![first, Item::ContractCall(call())].into(),
            ));
            assert!(apply(&tx, subject).is_none());
        }
    }

    /// Private payments move value through a pool's reserve account. None of their instructions
    /// is a signed deposit, even if the reserve is the called contract's own account.
    #[test]
    fn a_private_payment_pool_gives_no_receipt() {
        use iroha_data_model::{
            isi::privacy::{BootstrapPrivacyIronwoodPoolV1, SchedulePrivacyIronwoodLimitsUpdateV1},
            privacy::{OrchardLimitsV1, PrivacyIronwoodPoolBootstrapV1, PrivacyPoolIdV1},
        };
        let (_, payment, _) = crate::runtime::catalog::tests::privacy_resolution_instructions();
        let pool = PrivacyIronwoodPoolBootstrapV1::new(
            PrivacyPoolIdV1::new([0xD2; 32]),
            asset("coin"),
            AssetBalanceScope::Global,
            account(2),
        )
        .unwrap();
        for first in [
            payment,
            BootstrapPrivacyIronwoodPoolV1::new(pool).into(),
            SchedulePrivacyIronwoodLimitsUpdateV1::new(
                100,
                OrchardLimitsV1 {
                    max_action_count: 2,
                },
            )
            .into(),
        ] {
            let tx = signed(Executable::Batch(
                vec![Item::Instruction(first), Item::ContractCall(call())].into(),
            ));
            assert!(apply(&tx, 2).is_none());
        }
    }

    #[test]
    fn requires_original_call_and_complete_network_identity() {
        let transfer = payment(1, 2, 42, AssetBalanceScope::Global);
        let invoke = Item::ContractCall(call());
        let tx = signed(Executable::Batch(
            vec![transfer.clone(), invoke.clone()].into(),
        ));
        for scope in [
            Some(AssetBalanceScope::Dataspace(DataSpaceId::UNIVERSAL)),
            None,
        ] {
            assert!(
                SignedVaultDeposit::after_transfer(
                    context(&tx),
                    &tx,
                    &account(1),
                    1,
                    second(&tx),
                    &account(2),
                    |definition| {
                        assert_eq!(definition, &asset("coin"));
                        scope
                    },
                )
                .is_none()
            );
        }
        let check = |entry: NetworkEntry<'_>,
                     authority: &AccountId,
                     index: usize,
                     invocation: &ContractInvocation| {
            SignedVaultDeposit::after_transfer(
                entry,
                &tx,
                authority,
                index,
                invocation,
                &account(2),
                |_| Some(AssetBalanceScope::Global),
            )
            .is_some()
        };
        assert!(check(context(&tx), &account(1), 1, second(&tx)));
        assert!(!check(context(&tx), &account(3), 1, second(&tx)));
        assert!(!check(context(&tx), &account(1), 0, second(&tx)));
        assert!(!check(context(&tx), &account(1), 1, &second(&tx).clone()));
        let other = network(8);
        let foreign = Hash::new(b"other");
        for entry in [
            NetworkEntry {
                network_id: &other,
                ..context(&tx)
            },
            NetworkEntry {
                entrypoint_hash: Some(HashOf::from_untyped_unchecked(foreign)),
                ..context(&tx)
            },
            NetworkEntry {
                call_hash: Some(foreign),
                ..context(&tx)
            },
            NetworkEntry {
                transaction_hash: Some(HashOf::from_untyped_unchecked(foreign)),
                ..context(&tx)
            },
            NetworkEntry {
                ordinal: None,
                ..context(&tx)
            },
            NetworkEntry {
                ordinal: Some(u64::MAX),
                ..context(&tx)
            },
        ] {
            assert!(!check(entry, &account(1), 1, second(&tx)));
        }
        for executable in [
            Executable::ContractCall(call()),
            Executable::Batch(vec![invoke.clone()].into()),
            Executable::Batch(vec![invoke.clone(), transfer.clone()].into()),
            Executable::Batch(vec![transfer, invoke.clone(), invoke].into()),
        ] {
            let tx = signed(executable);
            let invocation = match tx.instructions() {
                Executable::ContractCall(c) => c,
                Executable::Batch(items) => items
                    .iter()
                    .find_map(|item| match item {
                        Item::ContractCall(c) => Some(c),
                        Item::Instruction(_) => None,
                    })
                    .unwrap(),
                _ => unreachable!(),
            };
            assert!(
                SignedVaultDeposit::after_transfer(
                    context(&tx),
                    &tx,
                    &account(1),
                    1,
                    invocation,
                    &account(2),
                    |_| Some(AssetBalanceScope::Global),
                )
                .is_none()
            );
        }
    }
}
