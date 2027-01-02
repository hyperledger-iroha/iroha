//! Two additions of the private-payments recipe, off-chain signing keys and signed vault deposits
//! (`specs/account_signing_keys.md`), used by an account of their own beside the bridge routes.
//!
//! A user of a route must not be this account: with a registered signing key, the validators refuse
//! requests that the controller signs.

use std::{
    num::NonZeroU64,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sync::{get_status_with_retry, get_status_with_retry_at_least};
use iroha::{
    blocking::Client,
    client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    },
    crypto::{Algorithm, Hash, KeyPair, Signature},
    data_model::{
        account::signing_key::{
            AccountSigningKeyV1, OffchainSignaturePurposeV1, OffchainSigningContextV1,
            TORII_CANONICAL_REQUEST_DOMAIN_TAG_V1,
        },
        executor::fault::IvmFaultKindV1,
        isi::{Transfer, account_signing_key::SetAccountSigningKeyV1},
        prelude::*,
        query::error::{FindError, QueryExecutionFail},
        sccp::escrow::sccp_taira_xor_asset_definition_id,
        smart_contract::{ContractAddress, ContractAlias},
        transaction::{error::TransactionRejectionReason, executable::ContractInvocation},
    },
    query::QueryError,
};
use iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
use iroha_test_network::{Network, NetworkPeer};
use iroha_test_samples::ALICE_ID;
use tokio::runtime::Runtime;

use super::contract_deployment::{
    contract_alias_management_permission, deploy_contract_locally_signed,
};

const ALIAS: &str = "signed_deposits_trial";
/// XOR that the user holds at first, and the only amount that the contract accepts.
const FUNDS: u32 = 100;
const DEPOSIT: u32 = 3;

fn key(label: &str) -> KeyPair {
    KeyPair::try_from_seed(
        format!("sccp_trial::rules::{label}").into_bytes(),
        Algorithm::Ed25519,
    )
    .expect("fixed seed")
}

fn user() -> AccountId {
    AccountId::new(key("user").public_key().clone())
}

/// Genesis registers and funds the user, and lets ALICE deploy the contract.
pub fn genesis() -> Vec<InstructionBox> {
    let xor = AssetId::new(sccp_taira_xor_asset_definition_id(), user());
    vec![
        Register::account(Account::new(user())).into(),
        Mint::asset_quantity(FUNDS, xor).into(),
        Grant::account_permission(CanManageSmartContractCode, ALICE_ID.clone()).into(),
        Grant::account_permission(
            contract_alias_management_permission(ALIAS),
            ALICE_ID.clone(),
        )
        .into(),
    ]
}

fn source() -> String {
    format!(
        r#"
seiyaku SignedDepositsTrial {{
  error enum DepositError {{ WrongReceipt = 1 }}
  kotoage fn deposit() authorize(anyone) {{
    let asset = AssetDefinitionId::parse("{}");
    let amount = quantity::try_from_int({DEPOSIT}).unwrap_or(0);
    let receipt = context::public_input(name: Name::parse("signed_vault_deposit_v1"));
    require(receipt == codec::encode(value: (asset, amount)), DepositError::WrongReceipt);
  }}
}}
"#,
        sccp_taira_xor_asset_definition_id()
    )
}

fn signing_key(generation: u32) -> KeyPair {
    key(&format!("signing key {generation}"))
}

fn client(peer: &NetworkPeer) -> Client {
    peer.client_for(&user(), key("user").private_key().clone())
}

fn height(client: &Client) -> Result<u64> {
    Ok(get_status_with_retry(client)?.blocks)
}

fn sign(client: &Client, items: Vec<ExecutableBatchItem>) -> SignedTransaction {
    TransactionBuilder::new(
        *client.client().network_id(),
        user(),
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000_000)),
    )
    .with_executable_batch(items)
    .sign(key("user").private_key())
}

/// Wait until `instructions` are applied, and return the height of the validator that says so.
fn submit<const N: usize>(client: &Client, instructions: [InstructionBox; N]) -> Result<u64> {
    let items = instructions.map(ExecutableBatchItem::Instruction).into();
    client.submit_transaction_and_wait(&sign(client, items))?;
    height(client)
}

/// The network has to execute `items` and to reject them for the reason that `expected` knows. A
/// time limit or a full queue is no refusal.
fn refused(
    client: &Client,
    name: &str,
    items: Vec<ExecutableBatchItem>,
    expected: &dyn Fn(&ValidationFail) -> bool,
) -> Result<()> {
    let Err(error) = client.submit_transaction_and_wait(&sign(client, items)) else {
        return Err(eyre!("{name} was accepted"));
    };
    ensure!(
        matches!(
            error.downcast_ref::<TransactionRejectionReason>(),
            Some(TransactionRejectionReason::Validation(fail)) if expected(fail)
        ),
        "{name} was refused for another reason: {error:?}"
    );
    Ok(())
}

/// Who signs a request of the user.
enum Signer<'a> {
    Controller,
    OffChain(&'a KeyPair, u32),
}

/// The answer of one validator to a request that needs the signature of the user.
async fn status(
    network_id: NetworkId,
    peer: &NetworkPeer,
    signer: Signer<'_>,
) -> Result<reqwest::StatusCode> {
    let timestamp = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let nonce = format!("rules-trial-{}", hex::encode(rand::random::<[u8; 16]>()));
    let url: reqwest::Url = format!(
        "{}/v1/accounts/{}/assets?limit=1",
        peer.torii_url().trim_end_matches('/'),
        user()
    )
    .parse()?;
    let message = canonical_network_request_signature_message(
        &network_id,
        &reqwest::Method::GET,
        &url,
        &[],
        timestamp,
        &nonce,
    )?;
    let account = user();
    let (public_key, signature) = match signer {
        Signer::Controller => {
            let key = key("user");
            let signature = Signature::try_new(key.private_key(), &message)?;
            (key.public_key().clone(), signature)
        }
        Signer::OffChain(key, generation) => {
            let context = OffchainSigningContextV1 {
                purpose: OffchainSignaturePurposeV1::ToriiCanonicalRequest,
                network_id: &network_id,
                account: &account,
                generation,
                domain_tag: TORII_CANONICAL_REQUEST_DOMAIN_TAG_V1,
            };
            let signature = context
                .sign(key.private_key(), &message)
                .map_err(|error| eyre!("off-chain signature: {error}"))?;
            (key.public_key().clone(), signature)
        }
    };
    let response = reqwest::Client::new()
        .get(url)
        .header(
            iroha_torii::HEADER_ACCOUNT,
            canonical_request_account_header_value(&account)?,
        )
        .header(
            iroha_torii::HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(&public_key)?,
        )
        .header(
            iroha_torii::HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            iroha_torii::HEADER_TIMESTAMP_MS,
            canonical_request_timestamp_header_value(timestamp)?,
        )
        .header(iroha_torii::HEADER_NONCE, nonce)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    Ok(response.status())
}

/// The signing key that one validator publishes for the user.
async fn registered_key(peer: &NetworkPeer) -> Result<AccountSigningKeyV1> {
    let url = format!(
        "{}/v1/accounts/{}/signing-key",
        peer.torii_url().trim_end_matches('/'),
        user()
    );
    let body = reqwest::Client::new()
        .get(url)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(norito::json::from_slice(&body)?)
}

/// The deployed contract, and what its vault and the user hold after the steps so far.
pub struct Rules {
    contract: ContractAddress,
    code_hash: Hash,
    vault: u32,
    generation: u32,
}

impl Rules {
    /// Deploy the contract that accepts only a receipt for exactly [`DEPOSIT`] XOR.
    pub fn deploy(network: &Network) -> Result<Self> {
        let artifact = kotodama_lang::compiler::Compiler::new()
            .compile_source(&source())
            .map_err(|error| eyre!("compile the deposit contract: {error}"))?;
        let alias = ContractAlias::from_components(ALIAS, None, "universal")?;
        let (contract, code_hash, _, _) =
            deploy_contract_locally_signed(&network.peer().client(), &artifact, alias)?;
        let code_hash = Hash::prehashed(
            hex::decode(code_hash)?
                .try_into()
                .map_err(|_| eyre!("a code hash has 32 bytes"))?,
        );
        Ok(Self {
            contract,
            code_hash,
            vault: 0,
            generation: 0,
        })
    }

    /// Register or rotate a signing key, use it on every validator, and pay one signed deposit.
    /// Every wrong variant has to be refused and to leave the balances unchanged.
    pub fn exercise(&mut self, network: &Network, runtime: &Runtime) -> Result<()> {
        self.signing_key(network, runtime).wrap_err("signing key")?;
        self.deposit(network).wrap_err("signed deposit")
    }

    fn signing_key(&mut self, network: &Network, runtime: &Runtime) -> Result<()> {
        let client = client(network.peer());
        let previous =
            (self.generation > 0).then(|| (signing_key(self.generation), self.generation));
        self.generation += 1;
        let current = signing_key(self.generation);
        let height = submit(
            &client,
            [SetAccountSigningKeyV1::install(user(), current.public_key().clone()).into()],
        )?;
        runtime.block_on(network.ensure_blocks(height))?;
        for (index, peer) in network.peers().iter().enumerate() {
            let request = |signer: Signer<'_>| {
                runtime
                    .block_on(status(network.network_id(), peer, signer))
                    .wrap_err_with(|| format!("validator {index}"))
            };
            let registered = runtime.block_on(registered_key(peer))?;
            ensure!(
                registered.public_key == *current.public_key()
                    && registered.generation == self.generation,
                "validator {index} names another signing key: {registered:?}"
            );
            let accepted = request(Signer::OffChain(&current, self.generation))?;
            ensure!(accepted.is_success(), "validator {index}: {accepted}");
            let foreign = key("foreign");
            let mut refused = vec![
                ("the controller", Signer::Controller),
                ("a foreign key", Signer::OffChain(&foreign, self.generation)),
                (
                    "a wrong generation",
                    Signer::OffChain(&current, self.generation + 1),
                ),
            ];
            if let Some((key, generation)) = &previous {
                refused.push(("the replaced key", Signer::OffChain(key, *generation)));
            }
            for (name, signer) in refused {
                let status = request(signer)?;
                ensure!(
                    status == reqwest::StatusCode::UNAUTHORIZED,
                    "validator {index} answers {status} to {name}"
                );
            }
        }
        if let Some((key, _)) = previous {
            let reused = SetAccountSigningKeyV1::install(user(), key.public_key().clone());
            refused(
                &client,
                "a replaced signing key",
                vec![ExecutableBatchItem::Instruction(reused.into())],
                &|fail| matches!(fail, ValidationFail::InstructionFailed(_)),
            )?;
        }
        println!("signing-key applied at height {height}");
        Ok(())
    }

    fn deposit(&mut self, network: &Network) -> Result<()> {
        let client = client(network.peer());
        let call = || {
            ExecutableBatchItem::ContractCall(ContractInvocation {
                contract_address: self.contract.clone(),
                expected_code_hash: self.code_hash,
                entrypoint: "deposit".into(),
                arguments: None,
            })
        };
        let pay = |amount: u32, to: AccountId| {
            let xor = AssetId::new(sccp_taira_xor_asset_definition_id(), user());
            ExecutableBatchItem::Instruction(Transfer::asset_quantity(xor, amount, to).into())
        };
        let vault = || self.contract.subject_id();
        let no_receipt = |fail: &ValidationFail| {
            matches!(fail, ValidationFail::IvmFault(fault)
                if fault.kind == IvmFaultKindV1::PermissionDenied)
        };
        let wrong_receipt = |fail: &ValidationFail| {
            matches!(fail, ValidationFail::ContractRejected(error)
                if error.code == 1 && error.name == "WrongReceipt")
        };
        let cases: [(
            &str,
            Vec<ExecutableBatchItem>,
            &dyn Fn(&ValidationFail) -> bool,
        ); 4] = [
            ("no payment", vec![call()], &no_receipt),
            (
                "another amount",
                vec![pay(DEPOSIT + 1, vault()), call()],
                &wrong_receipt,
            ),
            (
                "another payee",
                vec![pay(DEPOSIT, ALICE_ID.clone()), call()],
                &no_receipt,
            ),
            (
                "one payment for two calls",
                vec![pay(DEPOSIT, vault()), call(), call()],
                &no_receipt,
            ),
        ];
        for (name, items, expected) in cases {
            refused(&client, name, items, expected)?;
        }
        self.balances(network)?;
        let paid = sign(&client, vec![pay(DEPOSIT, vault()), call()]);
        client.submit_transaction_and_wait(&paid)?;
        self.vault += DEPOSIT;
        self.balances(network)?;
        // Whatever a validator answers to the same transaction, no later block may repeat it.
        let repeated = client.submit_transaction(&paid);
        submit(
            &client,
            [Log::new(Level::INFO, "after the deposit".into()).into()],
        )?;
        self.balances(network)
            .wrap_err_with(|| format!("the same deposit again: {repeated:?}"))?;
        println!("signed-deposit applied at height {}", height(&client)?);
        Ok(())
    }

    /// Every validator has to report the same holdings of the vault and of the user.
    fn balances(&self, network: &Network) -> Result<()> {
        let height = height(&network.peer().client())?;
        for peer in network.peers() {
            // ALICE may read every account. The user may not read the vault.
            let client = peer.client();
            get_status_with_retry_at_least(&client, height)?;
            for (owner, amount) in [
                (self.contract.subject_id(), self.vault),
                (user(), FUNDS - self.vault),
            ] {
                let xor = AssetId::new(sccp_taira_xor_asset_definition_id(), owner);
                let held = match client
                    .client()
                    .query_single(FindAssetById::new(xor.clone()))
                {
                    Ok(asset) => asset.value().clone(),
                    // Only the answer that this asset does not exist means zero.
                    Err(QueryError::Validation(ValidationFail::QueryFailed(
                        QueryExecutionFail::Find(FindError::Asset(missing)),
                    ))) if missing.as_ref() == &xor => Quantity::zero(),
                    Err(error) => return Err(error).wrap_err_with(|| format!("read {xor}")),
                };
                ensure!(
                    held == Quantity::from(amount),
                    "{xor} holds {held}, expected {amount}"
                );
            }
        }
        Ok(())
    }
}
