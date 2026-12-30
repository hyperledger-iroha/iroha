//! An adopted Taira store whose current blocks hold real history. Never in a release build.
//!
//! The archived blocks 1 to 3 are the public originals. The current blocks are signed by the
//! fixture committee of [`SuffixAuthor`]: block 4 has one unrelated transaction, block 5 one
//! asset transfer whose result carries one contract event, block 6 one multisig proposal.

use crate::{
    kura::taira_fixture::{ArchiveFixture, Startup},
    state::native_execution_tip::taira_fixture::{AdoptedTairaStore, Adoption},
    sumeragi::certified_chain::taira_suffix_fixture::SuffixAuthor,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    IntoKeyValue as _, Registrable as _,
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::{
        BlockExecutionContextBundle, ExternalExecutionContext, SignedBlock,
        consensus::SumeragiRootScope,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    isi::{InstructionBox, Transfer},
    smart_contract::{
        ContractAddress,
        entrypoint::{
            EntrypointReturnRecordV1, EntrypointStructTypeNodeV1, EntrypointValueTypeNodeV1,
            EntrypointValueTypeV1, entrypoint_return_schema_hash_v1,
        },
        event::{ContractEmissionV1, ContractEmissionsV1, ContractEventDescriptorV1},
    },
    transaction::{
        FeePaymentIntent, TransactionBuilder,
        signed::{SignedTransaction, TransactionEntrypoint, TransactionResult},
    },
};
use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};
use iroha_model_base::{
    domain::DomainId,
    topology::{DataSpaceId, LaneId},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    time::Duration,
};

/// What the blocks of [`AdoptedTairaStore::with_history`] hold.
pub struct AdoptedTairaHistory {
    /// A transaction that State knows at the archived height 2.
    pub archived: HashOf<SignedTransaction>,
    /// A transaction that State knows at the last archived height, A.
    pub last_archived: HashOf<SignedTransaction>,
    /// The transfer of 7 units in block 5. Its result carries the contract event `Accepted`.
    pub transfer: HashOf<SignedTransaction>,
    /// The definition that the transfer moves.
    pub definition: AssetDefinitionId,
    /// Signer of the transfer and of the multisig proposal.
    pub sender: AccountId,
    /// Recipient of the transfer.
    pub recipient: AccountId,
    /// Multisig account and nonce of the proposal in the tip block, height 6.
    pub proposal: (AccountId, MultisigProposalNonce),
}

/// Height at which State knows [`AdoptedTairaHistory::archived`].
const ARCHIVED_HEIGHT: u64 = 2;

fn emission(author: &SuffixAuthor, caller: &AccountId) -> ContractEmissionV1 {
    let payload_type = EntrypointValueTypeV1 {
        nodes: vec![EntrypointValueTypeNodeV1::Struct(
            EntrypointStructTypeNodeV1 {
                name: "Fixture::Accepted".into(),
                fields: Vec::new(),
            },
        )],
    };
    let schema = norito::encode_canonical(&payload_type).unwrap();
    ContractEmissionV1 {
        contract: ContractAddress::derive(&author.network(), caller, 2, DataSpaceId::UNIVERSAL)
            .unwrap(),
        code_hash: Hash::new(b"adopted history fixture contract"),
        entrypoint: 0,
        event: 0,
        caller: caller.clone(),
        definition: ContractEventDescriptorV1 {
            name: "Accepted".parse().unwrap(),
            payload_type,
        },
        payload: EntrypointReturnRecordV1 {
            schema_hash: entrypoint_return_schema_hash_v1(&schema),
            atoms: Vec::new(),
        },
    }
}

/// One unsigned proposal with one transaction, after a parent block of time `parent_time`.
fn proposal(
    author: &SuffixAuthor,
    parent_time: Duration,
    signer: &KeyPair,
    instruction: InstructionBox,
    events: Vec<ContractEmissionV1>,
) -> (SignedBlock, HashOf<SignedTransaction>) {
    let (parent_height, parent_hash, _, _) = author.parent();
    let time = parent_time + Duration::from_millis(1);
    let mut builder = TransactionBuilder::new(
        author.network(),
        AccountId::new(signer.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(parent_time);
    let signed = builder
        .with_instructions([instruction])
        .sign(signer.private_key());
    let hash = signed.hash();
    let input = crate::tx::AcceptedTransaction::new_unchecked(Cow::Owned(signed));
    let context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        input.hash_as_entrypoint(),
        LaneId::SINGLE,
        SumeragiRootScope::Global.dataspace_id(),
    )]);
    let (_, clock) = iroha_primitives::time::TimeSource::new_mock(time);
    let mut block = crate::block::BlockBuilder::new_with_time_source(vec![input], clock)
        .chain_with_parent_hash(0, parent_height, parent_hash)
        .with_execution_context(Some(context))
        .with_network_input_time_floor(time)
        .unwrap()
        .into_unsigned_proposal();
    let mut result = TransactionResult::new(Ok(Vec::new()));
    result.set_contract_events(ContractEmissionsV1::from_untrusted(events));
    block
        .set_execution_outputs(
            vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: 0,
                result,
                completions: Vec::new(),
            })],
            0,
            BTreeMap::default(),
            Vec::new(),
            iroha_data_model::nexus::AxtPolicySnapshot::default(),
            BTreeSet::default(),
            &ExecutionOutputLimits {
                max_outputs: 1024,
                max_output_bytes: 64 * 1024 * 1024,
                max_total_output_bytes: 128 * 1024 * 1024,
                max_executed_wire_bytes: 256 * 1024 * 1024,
            },
        )
        .unwrap();
    (block, hash)
}

impl AdoptedTairaStore {
    /// An adopted store with a transfer, a contract event and a multisig proposal above A.
    ///
    /// State also holds the table of committed transactions as the cut carries it over: every
    /// height is present, the archived heights with hashes only.
    ///
    /// # Panics
    /// The external proof archive named by `TAIRA_MIGRATION_INPUT_DIR` is missing or fails
    /// authentication, the fixture blocks do not certify, or State refuses the table.
    #[must_use]
    pub fn with_history() -> (Self, AdoptedTairaHistory) {
        let archive = ArchiveFixture::new();
        let mut author = SuffixAuthor::after(
            archive.anchor(),
            crate::sumeragi::test_chain::fixture_keys(),
            1_000,
        );
        let signer = KeyPair::from_seed(vec![0xD1; 32], Algorithm::Ed25519);
        let sender = AccountId::new(signer.public_key().clone());
        let recipient = AccountId::new(
            KeyPair::from_seed(vec![0xD2; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let domain = DomainId::try_new("adoptedhistory", "universal").unwrap();
        let definition =
            AssetDefinitionId::derive_from_components(domain.clone(), "coin".parse().unwrap());

        let unrelated = author.propose();
        let mut blocks = vec![author.commit(unrelated, None, None)];
        author.authorize(archive.anchor().height(), &blocks[0]);
        let transfer: InstructionBox = Transfer::asset_quantity(
            AssetId::new(definition.clone(), sender.clone()),
            7_u32,
            recipient.clone(),
        )
        .into();
        let nonce = MultisigProposalNonce::new([0x21; 32]).unwrap();
        let propose: InstructionBox =
            MultisigPropose::new(recipient.clone(), nonce, Vec::new(), None).into();
        let event = emission(&author, &sender);
        let mut hashes = Vec::new();
        for (instruction, events) in [(transfer, vec![event]), (propose, Vec::new())] {
            let time = blocks.last().unwrap().block.header().creation_time();
            let (block, hash) = proposal(&author, time, &signer, instruction, events);
            blocks.push(author.commit(block, None, None));
            hashes.push(hash);
        }

        let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
        let store = Self::assemble(
            archive,
            pins,
            blocks,
            Adoption {
                stored: 3,
                committed: 3,
                startup: Startup::Complete,
                anchored: true,
            },
        );
        store.kura().index_durable_journal_for_testing().unwrap();
        let mut world = store.state().world.block();
        for account in [&sender, &recipient] {
            let (id, value) = Account::new(account.clone())
                .build(&sender)
                .into_key_value();
            world.accounts.insert(id, value);
        }
        world.asset_definitions.insert(
            definition.clone(),
            AssetDefinition::numeric(
                definition.clone(),
                "Adopted history coin",
                AssetBalancePolicy::Global,
                Some(domain),
            )
            .build(&sender),
        );
        world.commit();
        let archived =
            HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(b"archived payment"));
        let last_archived = HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(
            b"last archived payment",
        ));
        store.carry_transaction_table(archived, last_archived);
        (
            store,
            AdoptedTairaHistory {
                archived,
                last_archived,
                transfer: hashes[0],
                definition,
                sender,
                recipient: recipient.clone(),
                proposal: (recipient, nonce),
            },
        )
    }

    fn carry_transaction_table(
        &self,
        archived: HashOf<SignedTransaction>,
        last_archived: HashOf<SignedTransaction>,
    ) {
        let tip = u64::try_from(self.state().committed_height()).unwrap();
        for height in 1..=tip {
            let entries: BTreeSet<HashOf<TransactionEntrypoint>> = if height > self.last_archived()
            {
                self.block(height)
                    .network_entrypoints()
                    .map(TransactionEntrypoint::hash)
                    .collect()
            } else if height == ARCHIVED_HEIGHT {
                BTreeSet::from([crate::tx::external_entrypoint_hash_from_signed_hash(
                    archived,
                )])
            } else if height == self.last_archived() {
                BTreeSet::from([crate::tx::external_entrypoint_hash_from_signed_hash(
                    last_archived,
                )])
            } else {
                BTreeSet::new()
            };
            let mut table = self.state().transactions.block();
            table.insert_block(
                entries,
                NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap(),
            );
            table.commit().unwrap();
        }
    }
}
