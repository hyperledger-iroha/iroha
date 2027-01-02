//! Exercise public Nexus with fresh keys, the ordinary faucet and signed, fee-paying calls.
//! The deployment controller invokes this after it has verified the installed programs.
//! Never load a node, operator or pre-funded client credential into this workflow.

use super::{
    DEFAULT_CHAIN_DISCRIMINANT, DEFAULT_CHAIN_ID, DEFAULT_GAS_ASSET_ID, DEFAULT_PUBLIC_ROOT,
};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    blocking::{Client, account_bootstrap::Client as Discovery},
    config::Config,
    data_model::{
        NetworkId,
        account::address::ChainDiscriminantGuard,
        asset::AssetBalancePolicy,
        isi::{sccp::RegisterSccpTokenV1, smart_contract_code::CommitContractDeployment},
        prelude::*,
        smart_contract::{ContractAddress, ContractAlias},
        transaction::{Executable, FeePaymentIntent, executable::ContractInvocation},
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_deploy::sora_network::public_nexus_crypto_policy;
use iroha_model_base::{domain::DomainId, metadata::Metadata, topology::DataSpaceId};
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_wallet::{
    WalletNetwork, WalletStore,
    onboarding::{FaucetRequest, OnboardingService, PreparationOptions},
    operations::{AccountService, NativeOperationKind},
};
use norito::json::{self, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    num::NonZeroU64,
    time::Duration,
};
use url::Url;

const WALLET: &str = "nexus";
const GAS: u64 = 1_500_000;

/// End-to-end exercise of a specific installed public network, with no privileged signer.
#[derive(clap::Args, Debug)]
pub struct VerifyPublic {
    /// Signed genesis identity from the deployment, never learned from the endpoint under test.
    #[arg(long)]
    network_id: NetworkId,
    /// Exact Torii origin. The controller supplies the origin bound to the installed ledger.
    #[arg(long, default_value = DEFAULT_PUBLIC_ROOT)]
    public_root: Url,
}

fn fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}

fn check_policy(
    expected: NetworkId,
    caps: &iroha_torii_shared::account_capabilities::AccountCapabilitiesV1,
) -> Result<()> {
    ensure!(
        caps.network_id == expected && caps.network_prefix == DEFAULT_CHAIN_DISCRIMINANT,
        "public Nexus network or address prefix differs from deployment"
    );
    let policy = public_nexus_crypto_policy();
    let required: BTreeSet<_> = policy
        .allowed_algorithms()
        .iter()
        .map(|a| a.as_static_str())
        .collect();
    let actual: BTreeSet<_> = caps.allowed_signing.iter().map(String::as_str).collect();
    ensure!(
        actual == required && actual.len() == caps.allowed_signing.len(),
        "public signing policy differs, missing {:?}, unexpected {:?}. Check the committed crypto_admission_policy_v1",
        required.difference(&actual),
        actual.difference(&required)
    );
    Ok(())
}

impl VerifyPublic {
    pub(crate) fn run(&self, mut out: impl Write) -> Result<()> {
        let _guard = ChainDiscriminantGuard::enter(DEFAULT_CHAIN_DISCRIMINANT);
        let network = WalletNetwork::new(
            self.network_id,
            DEFAULT_CHAIN_ID.into(),
            self.public_root.clone(),
            DEFAULT_CHAIN_DISCRIMINANT,
        )?;
        let discovery = Discovery::new(self.public_root.clone(), Duration::from_secs(30))?;
        check_policy(self.network_id, &discovery.capabilities()?)?;
        let temporary = tempfile::tempdir()?;
        let store = WalletStore::open(&temporary.path().join("wallets"), None)?;
        // Generate every key before spending faucet funds. A reduced client build must fail.
        let mut signers = BTreeMap::new();
        for &algorithm in public_nexus_crypto_policy().allowed_algorithms() {
            let key = KeyPair::try_random_with_algorithm(algorithm)
                .wrap_err_with(|| format!("generate {algorithm} account"))?;
            signers.insert(algorithm, key);
        }
        store.import_key_pair(WALLET, &network, &signers[&Algorithm::Ed25519])?;
        let config = store.load_config(WALLET)?;
        let client = Client::new(config.clone())?;
        fund(&store, &config, &discovery).wrap_err("fund ordinary Nexus account")?;
        let label = format!("verify{}", hex::encode(rand::random::<[u8; 8]>()));
        let domain =
            acquire_namespace(&store, &config, &label).wrap_err("acquire public namespace")?;
        let contract =
            exercise_contract(&client, &label).wrap_err("ordinary contract lifecycle")?;
        // Keep independent Applied receipts if a later, governed feature is unavailable.
        eprintln!("Verified public contract {}", json::to_json(&contract)?);
        let token = exercise_token(&client, &config, domain, signers)
            .wrap_err("ordinary token lifecycle")?;
        eprintln!(
            "Verified public SCCP registration {}",
            json::to_json(&token)?
        );
        // Reuse the registered issuer. This public challenge contains no private inputs.
        let affine = client
            .client()
            .post_taira_ram_lfe_affine(rand::random())
            .wrap_err("ordinary RAM-LFE affine evaluation")?;
        let report = norito::json!({
            "network_id": (self.network_id.to_string()),
            "account": (config.account.to_string()),
            "ram_lfe_affine": (json::to_value(&affine)?),
            "token": token,
            "contract": contract
        });
        writeln!(out, "{}", json::to_json(&report)?)?;
        Ok(())
    }
}

fn fund(store: &WalletStore, config: &Config, discovery: &Discovery) -> Result<()> {
    let policy = discovery.faucet_policy(config.network_id, config.account_chain_discriminant)?;
    ensure!(
        policy.asset_definition_id.to_string() == DEFAULT_GAS_ASSET_ID,
        "faucet must issue XOR"
    );
    let request = FaucetRequest {
        issuer: policy.authority,
        issuer_public_key: policy.authority_public_key,
        asset_definition: policy.asset_definition_id,
        amount: policy.amount,
        fee_payment: fee(),
    };
    let service = OnboardingService::new(config.clone())?;
    let path = store.operation_path(WALLET, "fund")?;
    let prepared = service.prepare_faucet_with_work_timeout(
        &request,
        &PreparationOptions::default(),
        &path,
        300,
    )?;
    if !prepared.status.is_complete() {
        service
            .submit_faucet_with_request(&path, &request, 90)?
            .require_complete()?;
    }
    Ok(())
}

fn acquire_namespace(store: &WalletStore, config: &Config, label: &str) -> Result<DomainId> {
    let name = format!("{label}.universal");
    let quote = iroha_wallet::namespace::prepare_domain_request(config, &name)?;
    let service = AccountService::new(config.clone())?;
    let path = store.operation_path(WALLET, "namespace")?;
    let prepared = service.prepare_alias(&quote.request, fee(), &path)?;
    if !prepared.status.is_complete() {
        service
            .submit(&path, NativeOperationKind::AliasSetup)?
            .require_complete()?;
    }
    Ok(DomainId::parse_fully_qualified(&name)?)
}

fn exercise_token(
    client: &Client,
    config: &Config,
    domain: DomainId,
    signers: BTreeMap<Algorithm, KeyPair>,
) -> Result<Value> {
    let id = AssetDefinitionId::derive_from_components(domain.clone(), "probe".parse()?);
    let definition = AssetDefinition::numeric(
        id.clone(),
        "Nexus verification",
        AssetBalancePolicy::Global,
        Some(domain),
    );
    let create = client
        .submit(Register::asset_definition(definition), fee())
        .wrap_err("register token")?;
    let owned = AssetId::of(id.clone(), config.account.clone());
    let supply = Quantity::from(1_u64);
    let mint = client
        .submit(Mint::asset_quantity(supply.clone(), owned.clone()), fee())
        .wrap_err("mint token")?;

    // Pass one token through every signer and back to the issuer. Send the remaining
    // fee allowance along with it so each step fits the same small transaction budget.
    let xor: AssetDefinitionId = DEFAULT_GAS_ASSET_ID.parse()?;
    let mut senders: Vec<_> = signers.into_iter().collect();
    senders.sort_by_key(|(algorithm, _)| *algorithm != Algorithm::Ed25519);
    let mut hashes = BTreeMap::new();
    let mut registrar = None;
    for (i, (algorithm, key_pair)) in senders.iter().enumerate() {
        let account = AccountId::new(key_pair.public_key().clone());
        let sender = Client::new(Config {
            key_pair: key_pair.clone(),
            account: account.clone(),
            ..config.clone()
        })?;
        let mut transfers = Vec::with_capacity(2);
        let next = if let Some((_, key)) = senders.get(i + 1) {
            let next = AccountId::new(key.public_key().clone());
            let allowance = 100 * u64::try_from(senders.len() - i - 1)?;
            transfers.push(Transfer::asset_quantity(
                AssetId::of(xor.clone(), account.clone()),
                Quantity::from(allowance),
                next.clone(),
            ));
            next
        } else {
            config.account.clone()
        };
        transfers.push(Transfer::asset_quantity(
            AssetId::of(id.clone(), account),
            supply.clone(),
            next,
        ));
        let transfer = sender
            .submit_all(transfers, fee())
            .wrap_err_with(|| format!("{algorithm} transfer must reach Applied"))?;
        hashes.insert(algorithm.as_static_str(), transfer.to_string());
        if *algorithm == Algorithm::Secp256k1 {
            registrar = Some(sender);
        }
    }
    let balance = client
        .client()
        .query_single(FindAssetById::new(owned.clone()))?;
    ensure!(
        balance.id() == &owned && balance.value() == &supply,
        "returned token supply differs"
    );
    let mut token = norito::json!({
        "definition": (id.to_string()), "create": (create.to_string()), "mint": (mint.to_string()),
        "transfers": hashes
    });
    eprintln!(
        "Verified public token round trip {}",
        json::to_json(&token)?
    );

    // SCCP charges XOR. Its registrar need not still hold the newly minted token.
    let sender = registrar.ok_or_else(|| eyre!("missing non-issuer SCCP registrar"))?;
    let account = sender.client().account().clone();
    ensure!(
        account != config.account,
        "SCCP registrar must be a non-issuer"
    );
    let bridge = client.sccp().capabilities().wrap_err("SCCP discovery")?;
    ensure!(
        &bridge.network_id == config.network_id.as_bytes()
            && bridge.chain_id == DEFAULT_CHAIN_ID
            && bridge.parameters.is_some_and(|p| p.enabled)
            && bridge
                .path_templates
                .iter()
                .any(|p| p == iroha_torii_shared::route_catalog::sccp::TOKEN.path()),
        "SCCP is disabled, missing the token endpoint, or serving a different network"
    );
    let hash = sender
        .submit(
            RegisterSccpTokenV1 {
                asset_definition: id.clone(),
            },
            fee(),
        )
        .wrap_err(
            "SCCP registration by a non-issuer failed. Check activation of iroha.sccp.tokens.v1",
        )?;
    let receipt = client
        .sccp()
        .token(&id)
        .wrap_err("read back paid SCCP registration")?;
    ensure!(
        receipt.asset_definition == id
            && receipt.registered_by == account
            && receipt.registered_at_height > 0,
        "SCCP registration receipt mismatch"
    );
    let fields = token
        .as_object_mut()
        .ok_or_else(|| eyre!("missing token results"))?;
    fields.insert("sccp".to_owned(), Value::from(hash.to_string()));
    fields.insert("registered_by".to_owned(), Value::from(account.to_string()));
    fields.insert(
        "registration_height".to_owned(),
        Value::from(receipt.registered_at_height),
    );
    Ok(token)
}

/// Compile the release exercise for both the public invocation and local IVM test.
pub(crate) fn contract_program(value: u32) -> Result<Vec<u8>> {
    // Vary the program so a prior run cannot supply the code registration or the readback.
    let source = format!(
        "seiyaku PublicCheck {{
        state StateMap<int, int> values;
        kotoage fn write() authorize(anyone) {{ values[1] = {value}; }}
        view fn read() authorize(anyone) -> int {{ return values.get(1).unwrap_or(0); }}
    }}"
    );
    let (artifact, _) = kotodama_lang::compiler::Compiler::new()
        .compile_source_with_manifest(&source)
        .map_err(|error| eyre!("compile public contract: {error}"))?;
    Ok(artifact)
}

fn exercise_contract(client: &Client, label: &str) -> Result<Value> {
    let signer = client.client();
    let value = rand::random::<u32>().max(1);
    let address = ContractAddress::derive(
        signer.network_id(),
        signer.account(),
        0,
        DataSpaceId::UNIVERSAL,
    )?;
    let alias = ContractAlias::from_components("probe", Some(label), "universal")?;
    let mut metadata = Metadata::default();
    for key in ["gov_contract_address", "contract_address"] {
        metadata.insert(key.parse()?, Json::new(address.to_string()));
    }
    let (deploy, code_hash) = crate::contracts::with_signed_artifact(
        &address,
        contract_program(value)?,
        signer.key_pair(),
        |mut instructions, code_hash| {
            instructions.push(
                CommitContractDeployment {
                    expected_deploy_nonce: 0,
                    contract_address: address.clone(),
                    code_hash,
                    contract_alias: alias,
                    lease_expiry_ms: None,
                    expected_previous_contract_address: None,
                }
                .into(),
            );
            Ok((
                client.submit_all_with_metadata(instructions, fee(), metadata)?,
                code_hash,
            ))
        },
    )?;
    let mut metadata = Metadata::default();
    for (key, text) in [
        ("contract_address", address.to_string()),
        ("contract_code_hash", code_hash.to_string()),
        ("contract_entrypoint", "write".to_owned()),
    ] {
        metadata.insert(key.parse()?, Json::new(text));
    }
    let call = Executable::ContractCall(ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: code_hash,
        entrypoint: "write".into(),
        arguments: None,
    });
    let (transaction, _) = crate::quote_and_sign_transaction(
        client,
        call,
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(GAS)),
        metadata,
    )?;
    let applied = client.submit_transaction_and_wait(&transaction)?;
    let view = signer.post_contract_view_json(
        signer.account(),
        Some(&address),
        None,
        "read",
        None,
        GAS,
    )?;
    let result = view
        .get("result")
        .ok_or_else(|| eyre!("contract view returned no result"))?;
    ensure!(
        result.as_u64() == Some(u64::from(value))
            || result.as_str() == Some(value.to_string().as_str()),
        "contract state readback mismatch"
    );
    Ok(
        norito::json!({"address": (address.to_string()), "deploy": (deploy.to_string()), "call": (applied.to_string()), "read": value}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf, Signature};
    use iroha_torii_shared::account_capabilities::AccountCapabilitiesV1;

    fn network(tag: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([tag])))
    }

    #[test]
    fn public_policy_requires_the_entire_registry_on_the_installed_network() {
        let mut caps = AccountCapabilitiesV1::from_policy(
            network(1),
            DEFAULT_CHAIN_DISCRIMINANT,
            &public_nexus_crypto_policy(),
        );
        caps.allowed_signing.reverse();
        check_policy(network(1), &caps).unwrap();
        assert!(check_policy(network(2), &caps).is_err());
        caps.network_prefix += 1;
        assert!(check_policy(network(1), &caps).is_err());
        caps.network_prefix = DEFAULT_CHAIN_DISCRIMINANT;
        for algorithm in Algorithm::ALL {
            let mut reduced = caps.clone();
            reduced
                .allowed_signing
                .retain(|a| a != algorithm.as_static_str());
            let error = check_policy(network(1), &reduced).unwrap_err();
            assert!(error.to_string().contains(algorithm.as_static_str()));
        }
        caps.allowed_signing.push(caps.allowed_signing[0].clone());
        assert!(check_policy(network(1), &caps).is_err());
    }

    #[test]
    fn public_release_can_generate_sign_and_verify_every_ordinary_key() {
        for &algorithm in Algorithm::ALL {
            let key = KeyPair::try_random_with_algorithm(algorithm).unwrap();
            let challenge = b"public Nexus release signature";
            let signature = Signature::try_new(key.private_key(), challenge).unwrap();
            signature.verify(key.public_key(), challenge).unwrap();
            assert!(
                signature
                    .verify(key.public_key(), b"other release")
                    .is_err()
            );
        }
    }

    #[test]
    fn public_contract_compiles_and_has_a_unique_signed_manifest() {
        let program = contract_program(54).unwrap();
        let other = contract_program(55).unwrap();
        let verified = ivm::verify_contract_artifact_with_declared_profile(&program).unwrap();
        assert_ne!(
            verified.code_hash,
            ivm::verify_contract_artifact_with_declared_profile(&other)
                .unwrap()
                .code_hash
        );
        for name in ["write", "read"] {
            assert!(
                verified
                    .contract_interface
                    .entrypoints
                    .iter()
                    .any(|entry| entry.name == name && entry.params.is_empty())
            );
        }
        let key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let address = ContractAddress::derive(
            &network(1),
            &AccountId::new(key.public_key().clone()),
            0,
            DataSpaceId::UNIVERSAL,
        )
        .unwrap();
        crate::contracts::with_signed_artifact(&address, program, &key, |instructions, hash| {
            assert_eq!(instructions.len(), 2);
            assert_eq!(hash, verified.code_hash);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn public_checks_fail_before_any_submission_for_an_unreachable_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = WalletStore::open(&dir.path().join("wallets"), None).unwrap();
        let url: Url = "http://127.0.0.1:0/".parse().unwrap();
        let net = WalletNetwork::new(
            network(1),
            DEFAULT_CHAIN_ID.into(),
            url.clone(),
            DEFAULT_CHAIN_DISCRIMINANT,
        )
        .unwrap();
        let key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        store.import_key_pair(WALLET, &net, &key).unwrap();
        let config = store.load_config(WALLET).unwrap();
        let client = Client::new(config.clone()).unwrap();
        let discovery = Discovery::new(url.clone(), Duration::from_secs(1)).unwrap();
        assert!(fund(&store, &config, &discovery).is_err());
        assert!(acquire_namespace(&store, &config, "ordinary").is_err());
        let signers = BTreeMap::from([(Algorithm::Ed25519, key)]);
        let domain = DomainId::parse_fully_qualified("ordinary.universal").unwrap();
        assert!(exercise_token(&client, &config, domain, signers).is_err());
        assert!(exercise_contract(&client, "ordinary").is_err());
        assert!(client.client().post_taira_ram_lfe_affine([1; 32]).is_err());
        let mut output = Vec::new();
        let command = VerifyPublic {
            network_id: network(1),
            public_root: url,
        };
        assert!(command.run(&mut output).is_err());
        assert!(output.is_empty());
    }
}
