//! Submit a registered baseline IVM contract with a normal account on a disposable Rust network.
use std::{env, fs, num::NonZeroU64, path::Path};

use eyre::{Result, ensure, eyre};
use iroha::{
    client::{AccountTransactionDraft, Client, FeeQuoteRequest},
    config::{Config, LoadPath},
    data_model::{
        isi::smart_contract_code::{
            CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
        },
        prelude::*,
        smart_contract::{
            ContractAddress, ContractAlias, ContractArtifactId, ContractInstance,
            manifest::ContractManifest,
        },
        transaction::executable::ContractInvocation,
    },
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    smart_contract::CanManageSmartContractCode,
};
use iroha_model_base::{metadata::Metadata, topology::DataSpaceId};

const LABEL: &str = "makoto_clock";

fn grants(account: &AccountId) -> Result<Vec<norito::json::Value>> {
    let alias = iroha_data_model::alias_setup::ResolvedAccountAliasV1::new(
        format!("{LABEL}@universal").parse()?,
        DataSpaceId::UNIVERSAL,
    );
    let manage = CanManageAccountAlias {
        scope: AccountAliasPermissionScope::Alias(alias),
    };
    // Use the structured genesis projection so a pre-installed grant can be
    // compared by its exact destination, permission name and payload.
    let destination = account.canonical_i105()?;
    [
        Permission::from(CanManageSmartContractCode),
        Permission::from(manage),
    ]
    .into_iter()
    .map(|permission| {
        let object = norito::json::value::to_value(&permission)?;
        Ok(norito::json!({"Grant": {"Permission": {"object": object, "destination": (destination.clone())}}}))
    })
    .collect()
}

fn deployment(
    cfg: &Config,
    dir: &Path,
    address: &ContractAddress,
    alias: &ContractAlias,
) -> Result<Vec<InstructionBox>> {
    let image = fs::read(dir.join("clock.to"))?;
    let unsigned: ContractManifest =
        norito::decode_canonical(&fs::read(dir.join("unsigned-manifest.nrt"))?)?;
    let hash = iroha_data_model::smart_contract::contract_code_hash(&image);
    ensure!(
        unsigned.code_hash == Some(hash) && unsigned.provenance.is_none(),
        "unexpected artifact or manifest"
    );
    let budget = iroha_allocation::AllocationBudget::new(10_485_760);
    let _scratch = budget.try_reserve_bytes(8_388_608)?;
    let ctx = norito::core::DecodeBudgetContext::try_new_owned(
        norito::DecodeLimits::new(16_384, 1_048_576, 16_384, 8_388_608, 256),
        &budget,
    )?;
    let manifest = unsigned.try_signed(&ctx, 1_048_576, &cfg.key_pair)?;
    let signing_bytes = manifest.signature_payload_bytes(&ctx, 1_048_576)?;
    let provenance = manifest
        .provenance
        .as_ref()
        .ok_or_else(|| eyre!("missing signed provenance"))?;
    provenance
        .signature
        .verify(&provenance.signer, &signing_bytes)?;
    let id = ContractArtifactId::new(DataSpaceId::UNIVERSAL, hash);
    let instance = ContractInstance {
        contract_address: address.clone(),
        contract_alias: Some(alias.clone()),
        code_hash: hash,
    };
    for (name, bytes) in [
        (
            "contract-address.bare",
            norito::codec::encode_adaptive(address),
        ),
        (
            "contract-artifact-id.bare",
            norito::codec::encode_adaptive(&id),
        ),
        (
            "contract-instance.bare",
            norito::codec::encode_adaptive(&instance),
        ),
        (
            "contract-manifest.bare",
            norito::codec::encode_adaptive(&manifest),
        ),
        ("contract-code.bare", norito::codec::encode_adaptive(&image)),
        ("manifest-payload.nrt", signing_bytes),
        (
            "manifest-signer.bin",
            provenance.signer.to_bytes().1.to_vec(),
        ),
        (
            "manifest-signature.bin",
            provenance.signature.payload().to_vec(),
        ),
    ] {
        fs::write(dir.join(name), bytes)?;
    }
    Ok(vec![
        RegisterSmartContractBytes {
            artifact_id: id,
            code: image,
        }
        .into(),
        RegisterSmartContractCode {
            artifact_id: id,
            manifest,
        }
        .into(),
        CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address: address.clone(),
            code_hash: hash,
            contract_alias: alias.clone(),
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        }
        .into(),
    ])
}

#[tokio::main]
async fn main() -> Result<()> {
    let values: Vec<_> = env::args().skip(1).collect();
    let [mode, file, directory] = values.as_slice() else {
        return Err(eyre!(
            "expected grants|authority|deploy|call CONFIG DIRECTORY"
        ));
    };
    let cfg = Config::load(LoadPath::Explicit(file))?;
    ensure!(
        cfg.torii_api_url.host_str() == Some("127.0.0.1")
            && cfg.chain.to_string() == "makoto-local-observer",
        "disposable loopback network required"
    );
    if mode == "grants" {
        println!("{}", norito::json::to_json(&grants(&cfg.account)?)?);
        return Ok(());
    }
    let dir = Path::new(directory);
    if mode == "authority" {
        fs::write(
            dir.join("authority.nrt"),
            norito::encode_canonical(&cfg.account)?,
        )?;
        return Ok(());
    }
    let address =
        ContractAddress::derive(&cfg.network_id, &cfg.account, 0, DataSpaceId::UNIVERSAL)?;
    if mode == "address" {
        println!("{}", address.as_str());
        return Ok(());
    }
    if mode == "simulate-identity" {
        let account = cfg.account.clone();
        let client = Client::builder(cfg).build()?;
        let (response, exact, low) = std::thread::Builder::new()
            .spawn(move || -> Result<_> {
                let simulate = |limit| {
                    client.post_contract_call_simulate_json(
                        &account,
                        Some(&address),
                        None,
                        "run",
                        None,
                        limit,
                    )
                };
                let response = simulate(100_000)?;
                let gas = response
                    .get("gas_used")
                    .and_then(norito::json::Value::as_u64)
                    .filter(|n| *n > 0)
                    .ok_or_else(|| eyre!("missing identity simulation gas: {response:?}"))?;
                let exact = simulate(gas)?;
                let low = simulate(gas - 1)?;
                ensure!(
                    exact.get("ok").and_then(norito::json::Value::as_bool) == Some(true)
                        && exact.get("gas_used").and_then(norito::json::Value::as_u64) == Some(gas)
                        && low.get("ok").and_then(norito::json::Value::as_bool) == Some(false),
                    "unexpected deployed gas boundary {exact:?} {low:?}"
                );
                Ok((response, exact, low))
            })?
            .join()
            .map_err(|_| eyre!("stock identity simulation worker failed"))??;
        fs::write(
            dir.join("simulation-controls.json"),
            norito::json::to_json(&norito::json!({"exact":exact,"below":low}))?,
        )?;
        println!("{}", norito::json::to_json(&response)?);
        return Ok(());
    }
    let artifact = fs::read(dir.join("clock.to"))?;
    let hash = iroha_data_model::smart_contract::contract_code_hash(&artifact);
    let alias = ContractAlias::from_components(LABEL, None, "universal")?;
    let mut metadata = Metadata::default();
    let (executable, gas, file) = match mode.as_str() {
        "deploy" => {
            metadata.insert(
                "gov_contract_address".parse()?,
                iroha::data_model::prelude::Json::new(address.to_string()),
            );
            (
                Executable::from(deployment(&cfg, dir, &address, &alias)?),
                None,
                "deployment.signed.nrt",
            )
        }
        "call" | "boolean" | "wrong-review" | "missing-review" | "false-argument" => {
            let mut arguments = None;
            if mode != "call" {
                let yes = mode != "false-argument";
                arguments = Some(fs::read(dir.join(format!("arg-{yes}.nrt")))?.try_into()?);
                if mode != "missing-review" {
                    metadata.insert(
                        "contract_payload".parse()?,
                        Json::new(norito::json!({"approved": (yes && mode != "wrong-review")})),
                    );
                }
            }
            let invocation = ContractInvocation {
                contract_address: address.clone(),
                expected_code_hash: hash,
                entrypoint: "run".into(),
                arguments,
            };
            metadata.insert(
                "contract_code_hash".parse()?,
                Json::new(invocation.expected_code_hash.to_string()),
            );
            metadata.insert(
                "contract_entrypoint".parse()?,
                Json::new(invocation.entrypoint.clone()),
            );
            (
                Executable::ContractCall(invocation),
                NonZeroU64::new(100_000),
                match mode.as_str() {
                    "wrong-review" => "wrong-review.signed.nrt",
                    "missing-review" => "missing-review.signed.nrt",
                    "false-argument" => "false-argument.signed.nrt",
                    _ => "invocation.signed.nrt",
                },
            )
        }
        _ => return Err(eyre!("unknown mode")),
    };
    metadata.insert(
        "contract_address".parse()?,
        iroha::data_model::prelude::Json::new(address.to_string()),
    );
    let account = Client::builder(cfg).build()?.account_client()?;
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        executable,
        FeePaymentIntent::authority(vec![], gas),
        metadata,
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    payload.fee_payment = quote.intent;
    let tx = account.sign_transaction(payload)?;
    fs::write(dir.join(file), norito::encode_canonical(&tx)?)?;
    let committed = account.submit_transaction_and_wait(&tx).await?;
    println!("{committed:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grants_are_typed_and_scoped_to_the_disposable_caller() {
        let key = iroha::crypto::KeyPair::random_with_algorithm(iroha::crypto::Algorithm::Ed25519);
        let account = AccountId::new(key.public_key().clone());
        let permissions = grants(&account).unwrap();
        assert_eq!(permissions.len(), 2);
        let destination = account.canonical_i105().unwrap();
        let code =
            norito::json::value::to_value(&Permission::from(CanManageSmartContractCode)).unwrap();
        assert_eq!(
            permissions[0],
            norito::json!({"Grant": {"Permission": {"object": code, "destination": destination}}})
        );
        let literal = norito::json::to_json(&permissions[1]).unwrap();
        assert!(literal.contains("CanManageAccountAlias") && literal.contains(LABEL));
    }
}
