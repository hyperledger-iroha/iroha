//! Private payments (`specs/ironwood_runtime_transition.md`) on a network with the bridge
//! accounting, used by two accounts of their own.
//!
//! The founding recipe creates no pool. A holder of `CanEnactGovernance` creates one here, as on a
//! real network. The payer then moves XOR into the pool, pays the payee privately, and the payee
//! moves the received XOR out again. Every proof is a real one, built with the public wallet
//! functions from the notes that the wallets decrypt.

use std::num::NonZeroU64;

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sync::{get_status_with_retry, get_status_with_retry_at_least};
use iroha::{
    blocking::Client,
    crypto::{Algorithm, KeyPair},
    data_model::{
        asset::AssetBalanceScope,
        isi::privacy::{BootstrapPrivacyIronwoodPoolV1, SubmitPrivacyIronwoodProofV1},
        prelude::*,
        privacy::{
            OrchardHalo2ActionsStatementV1, PrivacyConsensusLimitsV1,
            PrivacyIronwoodPoolBootstrapV1, PrivacyNativeConsensusBindingV1,
            PrivacyOrchardActionV1, PrivacyPoolIdV1, PrivacyProofBytesV1, PrivacyRootV1,
            PrivacyRuntimeProofEnvelopeV1, PrivacyRuntimeProofV1, PrivacyRuntimeProtocolIdV1,
            PrivacyRuntimeStatementV1, PrivacyStatementContextV1, PrivacyTransactionIntentDigestV1,
            PrivacyValueBalanceDirectionV1, PrivacyValueBalanceV1,
        },
        query::error::{FindError, QueryExecutionFail},
        sccp::{escrow::sccp_taira_xor_asset_definition_id, registry::SCCP_ROUTE_NETWORKS_V1},
    },
    query::QueryError,
};
use iroha_core::smartcontracts::isi::sccp::escrow::escrow_account;
use iroha_core_privacy::{
    privacy_engines::orchard::{
        IronwoodOutputProverInputV1, OrchardSpendProverInputV1, authorize_ironwood_bundle_v1,
        ironwood_wallet::{
            authentication_path_v1, decrypt_outputs_v1, output_from_wallet_parts_v1,
            recipient_address_v1,
        },
        orchard_empty_root_v1, prepare_ironwood_bundle_v1,
    },
    privacy_profiles::compiled_privacy_profile_v1,
};
use iroha_executor_data_model::permission::governance::CanEnactGovernance;
use iroha_test_network::Network;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
use zeroize::Zeroizing;

const PROTOCOL: PrivacyRuntimeProtocolIdV1 = PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1;
/// XOR that the payer holds at first.
const FUNDS: u32 = 100;
/// XOR that one round moves into the pool, and the part of it that the payee gets.
const SHIELD: u32 = 5;
const PAYMENT: u32 = 2;

/// An account with a private wallet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Party {
    Payer,
    Payee,
    /// Backs the pool with public XOR. It signs nothing.
    Reserve,
}

impl Party {
    fn key(self) -> KeyPair {
        let label = match self {
            Self::Payer => "payer",
            Self::Payee => "payee",
            Self::Reserve => "reserve",
        };
        KeyPair::try_from_seed(
            format!("sccp_trial::payments::{label}").into_bytes(),
            Algorithm::Ed25519,
        )
        .expect("fixed seed")
    }

    fn account(self) -> AccountId {
        AccountId::new(self.key().public_key().clone())
    }

    /// The key that spends the private notes of this wallet, for this throwaway network only.
    fn spending_key(self) -> [u8; 32] {
        [if self == Self::Payer { 0x61 } else { 0x62 }; 32]
    }

    fn address(self) -> Result<[u8; 43]> {
        Ok(recipient_address_v1(self.spending_key(), false, 0)?)
    }
}

fn xor(party: Party) -> AssetId {
    AssetId::new(sccp_taira_xor_asset_definition_id(), party.account())
}

fn pool() -> Result<PrivacyIronwoodPoolBootstrapV1> {
    PrivacyIronwoodPoolBootstrapV1::new(
        PrivacyPoolIdV1::new([0xD2; 32]),
        sccp_taira_xor_asset_definition_id(),
        AssetBalanceScope::Global,
        Party::Reserve.account(),
    )
    .map_err(|error| eyre!("the pool: {error}"))
}

/// Genesis registers the accounts, funds the payer, and lets ALICE create the pool.
pub fn genesis() -> Vec<InstructionBox> {
    let mut instructions: Vec<InstructionBox> = [Party::Payer, Party::Payee, Party::Reserve]
        .map(|party| Register::account(Account::new(party.account())).into())
        .into();
    instructions.push(Mint::asset_quantity(FUNDS, xor(Party::Payer)).into());
    instructions.push(Grant::account_permission(CanEnactGovernance, ALICE_ID.clone()).into());
    instructions
}

fn transaction(network: &Network, authority: AccountId) -> TransactionBuilder {
    TransactionBuilder::new(
        network.network_id(),
        authority,
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000_000)),
    )
}

fn height(client: &Client) -> Result<u64> {
    Ok(get_status_with_retry(client)?.blocks)
}

/// What a dishonest payer changes in an otherwise valid payment.
#[derive(Clone, Copy, Debug)]
enum Forgery {
    Proof,
    Amount,
}

/// A private note that a wallet can spend: its owner, its value, and its place in the pool.
struct Held {
    statement: usize,
    action: usize,
    position: usize,
    value: u32,
}

/// What the wallets know of the pool: every statement that entered it, in order.
pub struct Payments {
    statements: Vec<OrchardHalo2ActionsStatementV1>,
    /// The latest note that a payment spent, and that payment.
    spent: Option<(Held, SignedTransaction)>,
    payer: u32,
    payee: u32,
    reserve: u32,
}

impl Payments {
    /// Create the pool. Nobody without the right may do so.
    pub fn open(network: &Network) -> Result<Self> {
        let create = |key: &KeyPair| {
            let account = AccountId::new(key.public_key().clone());
            let transaction = transaction(network, account.clone())
                .with_instructions([BootstrapPrivacyIronwoodPoolV1::new(pool()?)])
                .sign(key.private_key());
            network
                .peer()
                .client_for(&account, key.private_key().clone())
                .submit_transaction_and_wait(&transaction)
        };
        let refused = create(&Party::Payer.key()).expect_err("a user without the right did it");
        ensure!(
            format!("{refused:?}").contains("CanEnactGovernance"),
            "the pool was refused for another reason: {refused:?}"
        );
        create(&ALICE_KEYPAIR)?;
        let client = network.peer().client();
        println!("pool applied at height {}", height(&client)?);
        Ok(Self {
            statements: Vec::new(),
            spent: None,
            payer: FUNDS,
            payee: 0,
            reserve: 0,
        })
    }

    /// Move XOR into the pool, pay privately and take the payment out. A second use of the same
    /// payment has to be refused and to leave every balance unchanged. The bridge must not notice
    /// any of it: the supply of XOR and the escrow of every route stay the same. A note that an
    /// earlier round spent stays spent, also after a restart of the validators.
    pub fn exercise(&mut self, network: &Network) -> Result<()> {
        let before = bridge_view(network)?;
        if let Some((note, repeated)) = &self.spent {
            self.refuse_second_spend(network, note, repeated)
                .wrap_err("a note of an earlier round")?;
        }
        self.shield(network).wrap_err("shield")?;
        self.pay(network).wrap_err("private transfer")?;
        self.unshield(network).wrap_err("unshield")?;
        let after = bridge_view(network)?;
        ensure!(
            before == after,
            "private payments changed the supply or an escrow: {before:?}, then {after:?}"
        );
        Ok(())
    }

    fn shield(&mut self, network: &Network) -> Result<()> {
        let output = output(Party::Payer, SHIELD)?;
        let signed = self.sign(network, Party::Payer, vec![], vec![output])?;
        self.apply(network, Party::Payer, signed)?;
        self.payer -= SHIELD;
        self.reserve += SHIELD;
        self.balances(network)?;
        println!(
            "shield applied at height {}",
            height(&network.peer().client())?
        );
        Ok(())
    }

    fn pay(&mut self, network: &Network) -> Result<()> {
        let note = self.newest(Party::Payer)?;
        let outputs = vec![
            output(Party::Payee, PAYMENT)?,
            output(Party::Payer, note.value - PAYMENT)?,
        ];
        let spend = self.spend(Party::Payer, &note)?;
        let signed = self.sign(network, Party::Payer, vec![spend], outputs)?;
        let (transaction, statement) = &signed;
        ensure!(
            statement.value_balance == PrivacyValueBalanceV1::balanced(),
            "a private transfer moves no public XOR"
        );
        let repeated = transaction.clone();
        self.apply(network, Party::Payer, signed)?;
        // No public balance shows the payment.
        self.balances(network)?;
        println!(
            "private-transfer applied at height {}",
            height(&network.peer().client())?
        );
        self.refuse_second_spend(network, &note, &repeated)?;
        self.spent = Some((note, repeated));
        Ok(())
    }

    fn unshield(&mut self, network: &Network) -> Result<()> {
        let note = self.newest(Party::Payee)?;
        ensure!(note.value == PAYMENT, "the payee received {}", note.value);
        self.refuse_false_payments(network, &note)?;
        let spend = self.spend(Party::Payee, &note)?;
        let signed = self.sign(network, Party::Payee, vec![spend], vec![])?;
        self.apply(network, Party::Payee, signed)?;
        self.payee += PAYMENT;
        self.reserve -= PAYMENT;
        self.balances(network)?;
        println!(
            "unshield applied at height {}",
            height(&network.peer().client())?
        );
        Ok(())
    }

    /// The payee damages the proof of its withdrawal, then claims more XOR than its note holds.
    fn refuse_false_payments(&self, network: &Network, note: &Held) -> Result<()> {
        let client = network.peer().client_for(
            &Party::Payee.account(),
            Party::Payee.key().private_key().clone(),
        );
        for forgery in [Forgery::Proof, Forgery::Amount] {
            let spend = self.spend(Party::Payee, note)?;
            let (forged, _) =
                self.sign_with(network, Party::Payee, vec![spend], vec![], Some(forgery))?;
            let refused = client
                .submit_transaction_and_wait(&forged)
                .expect_err("a false payment was accepted");
            let reason = match forgery {
                Forgery::Proof => "Halo2 action proof is invalid",
                Forgery::Amount => "signature is invalid",
            };
            ensure!(
                format!("{refused:?}").contains(reason),
                "{forgery:?} was refused for another reason: {refused:?}"
            );
            self.balances(network)?;
        }
        Ok(())
    }

    /// The payer signs a new transaction that spends the note of `repeated` once more.
    fn refuse_second_spend(
        &self,
        network: &Network,
        note: &Held,
        repeated: &SignedTransaction,
    ) -> Result<()> {
        let spend = self.spend(Party::Payer, note)?;
        let (again, _) = self.sign(
            network,
            Party::Payer,
            vec![spend],
            vec![output(Party::Payer, note.value)?],
        )?;
        ensure!(again.hash() != repeated.hash(), "the same transaction");
        let client = network.peer().client_for(
            &Party::Payer.account(),
            Party::Payer.key().private_key().clone(),
        );
        let refused = client
            .submit_transaction_and_wait(&again)
            .expect_err("a private note was spent twice");
        ensure!(
            format!("{refused:?}").contains("nullifier was already consumed"),
            "the second spend was refused for another reason: {refused:?}"
        );
        self.balances(network)
    }

    /// Commitments of the pool in the order of the ledger.
    fn commitments(&self) -> Vec<[u8; 32]> {
        self.statements
            .iter()
            .flat_map(|statement| &statement.actions)
            .map(|action| action.note_commitment)
            .collect()
    }

    /// The last note of a wallet, found by decrypting every action of the pool.
    fn newest(&self, party: Party) -> Result<Held> {
        let mut offset = 0;
        let mut newest = None;
        for (index, statement) in self.statements.iter().enumerate() {
            for note in decrypt_outputs_v1(statement, party.spending_key(), false)? {
                newest = Some(Held {
                    statement: index,
                    action: note.action_index(),
                    position: offset + note.action_index(),
                    value: u32::try_from(note.value())?,
                });
            }
            offset += statement.actions.len();
        }
        newest.ok_or_else(|| eyre!("the wallet holds no note"))
    }

    /// Open a note against the newest root of the pool.
    fn spend(&self, party: Party, held: &Held) -> Result<OrchardSpendProverInputV1> {
        let key = party.spending_key();
        let position = u32::try_from(held.position)?;
        let (anchor, path) = authentication_path_v1(&self.commitments(), position)?;
        let note = decrypt_outputs_v1(&self.statements[held.statement], key, false)?
            .into_iter()
            .find(|note| note.action_index() == held.action)
            .ok_or_else(|| eyre!("the note is gone"))?;
        Ok(note.into_spend(Zeroizing::new(key), position, &path, anchor)?)
    }

    /// Build a real proof and the only transaction that may carry it.
    fn sign(
        &self,
        network: &Network,
        party: Party,
        spends: Vec<OrchardSpendProverInputV1>,
        outputs: Vec<IronwoodOutputProverInputV1>,
    ) -> Result<(SignedTransaction, OrchardHalo2ActionsStatementV1)> {
        self.sign_with(network, party, spends, outputs, None)
    }

    fn sign_with(
        &self,
        network: &Network,
        party: Party,
        spends: Vec<OrchardSpendProverInputV1>,
        outputs: Vec<IronwoodOutputProverInputV1>,
        forgery: Option<Forgery>,
    ) -> Result<(SignedTransaction, OrchardHalo2ActionsStatementV1)> {
        let commitments = self.commitments();
        let anchor = if commitments.is_empty() {
            orchard_empty_root_v1()
        } else {
            authentication_path_v1(&commitments, 0)?.0
        };
        let prepared = prepare_ironwood_bundle_v1(anchor, spends, outputs, 1)
            .map_err(|error| eyre!("prepare: {error}"))?;
        let draft = prepared.public_draft();
        let profile = compiled_privacy_profile_v1(PROTOCOL)
            .map_err(|error| eyre!("the compiled profile: {error}"))?;
        let pool = pool()?;
        let network_id = network.network_id();
        let mut statement = OrchardHalo2ActionsStatementV1 {
            context: PrivacyStatementContextV1 {
                network_id,
                action_index: 0,
                transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0; 32]),
                parameter_id: profile.parameter_id,
                parameter_digest: profile.parameter_digest,
                verifier_digest: profile.verifier_digest,
                statement_schema_digest: profile.statement_schema_digest,
                engine_manifest_digest: profile.engine_manifest_digest,
            },
            asset_definition_id: pool.asset_definition_id,
            public_balance_scope: pool.public_balance_scope,
            pool_id: pool.pool_id,
            anchor: PrivacyRootV1::new(anchor),
            // The pool starts with epoch 1, and every statement advances it by one.
            anchor_epoch: u64::try_from(self.statements.len())? + 1,
            actions: draft
                .actions
                .iter()
                .map(|action| PrivacyOrchardActionV1 {
                    nullifier: action.nullifier,
                    randomized_key: action.randomized_key,
                    note_commitment: action.note_commitment,
                    ephemeral_key: action.ephemeral_key,
                    encrypted_note: action.encrypted_note.to_vec(),
                    outgoing_ciphertext: action.outgoing_ciphertext.to_vec(),
                    value_commitment: action.value_commitment,
                })
                .collect(),
            value_balance: PrivacyValueBalanceV1 {
                direction: match draft.value_balance {
                    0 => PrivacyValueBalanceDirectionV1::Balanced,
                    ..0 => PrivacyValueBalanceDirectionV1::IntoPool,
                    _ => PrivacyValueBalanceDirectionV1::OutOfPool,
                },
                amount: draft.value_balance.unsigned_abs().into(),
            },
            expiry_height: height(&network.peer().client())? + 1_000,
        };
        if let Some(Forgery::Amount) = forgery {
            statement.value_balance.amount += 1;
        }
        let mut transaction = transaction(network, party.account());
        let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        transaction.set_creation_time(created);
        // The proof signs the intent of the transaction that carries it, without the proof itself.
        let intent = transaction
            .clone()
            .with_instructions([submission(&statement, vec![0; 1])?])
            .into_payload()?
            .privacy_transaction_intent_digest_v1()
            .map_err(|error| eyre!("the transaction intent: {error}"))?;
        statement.context.transaction_intent_digest = intent;
        let limits = PrivacyConsensusLimitsV1::taira_default();
        let genesis = *network.genesis().0.hash().as_ref();
        let binding = PrivacyNativeConsensusBindingV1::new(&statement.context, genesis, &limits)
            .map_err(|error| eyre!("the consensus binding: {error}"))?;
        let mut proved = authorize_ironwood_bundle_v1(prepared, &binding, &limits)
            .map_err(|error| eyre!("authorize: {error}"))?;
        if let Some(Forgery::Proof) = forgery {
            let middle = proved.authorization.len() / 2;
            proved.authorization[middle] ^= 1;
        }
        let signed = transaction
            .with_instructions([submission(&statement, proved.authorization)?])
            .sign(party.key().private_key());
        Ok((signed, statement))
    }

    fn apply(
        &mut self,
        network: &Network,
        party: Party,
        (transaction, statement): (SignedTransaction, OrchardHalo2ActionsStatementV1),
    ) -> Result<()> {
        network
            .peer()
            .client_for(&party.account(), party.key().private_key().clone())
            .submit_transaction_and_wait(&transaction)?;
        // A public network charges a fee for these bytes. The fees of this one are zero.
        println!(
            "private payment of {} bytes",
            iroha_data_model::transaction::fee_metered_bytes(&transaction)?
        );
        self.statements.push(statement);
        Ok(())
    }

    /// Every validator has to report the same public XOR of the three accounts.
    fn balances(&self, network: &Network) -> Result<()> {
        let height = height(&network.peer().client())?;
        for peer in network.peers() {
            let client = peer.client();
            get_status_with_retry_at_least(&client, height)?;
            for (party, amount) in [
                (Party::Payer, self.payer),
                (Party::Payee, self.payee),
                (Party::Reserve, self.reserve),
            ] {
                let id = xor(party);
                let held = held(&client, &id)?;
                ensure!(
                    held == Quantity::from(amount),
                    "{id} holds {held}, expected {amount}"
                );
            }
        }
        Ok(())
    }
}

fn held(client: &Client, id: &AssetId) -> Result<Quantity> {
    match client.client().query_single(FindAssetById::new(id.clone())) {
        Ok(asset) => Ok(asset.value().clone()),
        // Only the answer that this asset does not exist means zero.
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == id => Ok(Quantity::zero()),
        Err(error) => Err(error).wrap_err_with(|| format!("read {id}")),
    }
}

/// The supply of XOR and the XOR in the escrow of every route, equal on every validator.
fn bridge_view(network: &Network) -> Result<Vec<Quantity>> {
    let height = height(&network.peer().client())?;
    let definition = sccp_taira_xor_asset_definition_id();
    let mut views = Vec::new();
    for peer in network.peers() {
        let client = peer.client();
        get_status_with_retry_at_least(&client, height)?;
        let supply = client
            .client()
            .query_single(FindAssetDefinitionById::new(definition.clone()))?
            .total_quantity()
            .clone();
        let mut view = vec![supply];
        for route in SCCP_ROUTE_NETWORKS_V1 {
            let escrow = escrow_account(&network.network_id(), route)
                .ok_or_else(|| eyre!("{route:?} has no escrow account"))?;
            view.push(held(&client, &AssetId::new(definition.clone(), escrow))?);
        }
        views.push(view);
    }
    ensure!(
        views.windows(2).all(|pair| pair[0] == pair[1]),
        "the validators disagree: {views:?}"
    );
    views.pop().ok_or_else(|| eyre!("no validator"))
}

fn output(party: Party, value: u32) -> Result<IronwoodOutputProverInputV1> {
    Ok(output_from_wallet_parts_v1(
        party.address()?,
        value.into(),
        &[0; 512],
    )?)
}

fn submission(
    statement: &OrchardHalo2ActionsStatementV1,
    authorization: Vec<u8>,
) -> Result<SubmitPrivacyIronwoodProofV1> {
    let envelope = PrivacyRuntimeProofEnvelopeV1::bind_v1(
        PrivacyRuntimeStatementV1::IronwoodHalo2ActionsV1(statement.clone()),
        PrivacyRuntimeProofV1::IronwoodHalo2ActionsV1(PrivacyProofBytesV1::new(authorization)),
    )
    .map_err(|error| eyre!("the proof envelope: {error}"))?;
    let envelope = envelope
        .try_into()
        .map_err(|_| eyre!("an Ironwood envelope has its own instruction"))?;
    Ok(SubmitPrivacyIronwoodProofV1::new(envelope))
}
