//! Execute signed asset operations on a disposable Rust network and read their asset balances and Kura outcomes.

use std::{
    env, fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, ensure, eyre};
use iroha::{
    client::{
        AccountClient, AccountTransactionDraft, Client, FeeQuoteRequest,
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
    },
    config::{Config, LoadPath},
    crypto::{Algorithm, KeyPair, PublicKey, Signature},
    data_model::{
        block::{consensus::RootFeePolicy, decode_framed_signed_block},
        executor::ValidationFail,
        isi::error::{InstructionExecutionError, MathError},
        prelude::*,
        query::{
            asset::prelude::{FindAssetById, FindAssetDefinitionById},
            error::{FindError, QueryExecutionFail},
            executor::FindParameters,
        },
        transaction::error::TransactionRejectionReason,
    },
    query::QueryError,
};
use iroha_model_base::domain::DomainId;
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    decode_unverified_native_resource_names_state_v1,
};
use rand::{TryRng, rngs::SysRng};

/// Read the native complete World at an idle local validator's certified cut.
async fn capture_world(config: &Config, height: u64, path: &Path, carrier: bool) -> Result<()> {
    ensure!(
        config.torii_api_url.host_str() == Some("127.0.0.1"),
        "expected disposable loopback validator"
    );
    let mut challenge = [0u8; 32];
    SysRng.try_fill_bytes(&mut challenge)?;
    let salt = hex::encode(challenge);
    let nonce = &salt[..24];
    let url = config.torii_api_url.join(&format!(
        "{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{salt}"
    ))?;
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let message = canonical_network_request_signature_message(
        &config.network_id,
        &http::Method::GET,
        &url,
        &[],
        now,
        nonce,
    )?;
    let signature = Signature::try_new(config.key_pair.private_key(), &message)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()?;
    let mut response = client
        .get(url)
        .header("accept", "application/x-norito")
        .header(
            "x-iroha-account",
            canonical_request_account_header_value(&config.account)?,
        )
        .header(
            "x-iroha-signature",
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            "x-iroha-public-key",
            canonical_request_public_key_header_value(config.key_pair.public_key())?,
        )
        .header("x-iroha-timestamp-ms", now.to_string())
        .header("x-iroha-nonce", nonce)
        .header("x-iroha-finality-challenge", salt)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1 - bytes.len(),
            "World response exceeds native bound"
        );
        bytes.extend_from_slice(&chunk);
    }
    let native = decode_unverified_native_resource_names_state_v1(&bytes)?;
    ensure!(
        native.attestation.body.network_id == config.network_id
            && native.attestation.body.challenge == challenge
            && native.attestation.body.finality_proof.height() == height,
        "validator returned another cut"
    );
    if !carrier {
        fs::write(
            path.with_extension("contract-keys.bare"),
            norito::codec::encode_adaptive(&native.smart_contract_keys),
        )?;
    }
    let world = native.world_snapshot;
    let root = world.root()?;
    println!(
        "{} {} {}",
        world.entries.len(),
        hex::encode(world.schema_hash.as_ref()),
        hex::encode(root.as_ref())
    );
    fs::write(
        path,
        if carrier {
            bytes
        } else {
            norito::to_bytes(&world)?
        },
    )?;
    Ok(())
}

fn sample_definition() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("Kagami sample domain"),
        "sample".parse().expect("Kagami sample asset"),
    )
}

async fn sign(
    account: &AccountClient,
    instructions: Vec<InstructionBox>,
) -> Result<SignedTransaction> {
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        Executable::from(instructions),
        FeePaymentIntent::authority(vec![], None),
        Default::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    payload.fee_payment = quote.intent;
    Ok(account.sign_transaction(payload)?)
}

async fn model_owner(account: &AccountClient, id: &AssetDefinitionId) -> Result<AccountId> {
    let definition = account
        .query_single(FindAssetDefinitionById::new(id.clone()))
        .await?;
    Ok(definition.owned_by().clone())
}

async fn holding(account: &AccountClient, asset: &AssetId) -> Result<Option<String>> {
    match account
        .query_single(FindAssetById::new(asset.clone()))
        .await
    {
        Ok(holding) => Ok(Some(holding.value().to_string())),
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == asset => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn outcome(
    block_wire: &[u8],
    signed: &[u8],
    mode: &str,
    subject: Option<&AccountId>,
) -> Result<&'static str> {
    let block = decode_framed_signed_block(block_wire)?;
    let submitted: SignedTransaction = norito::decode_from_bytes(signed)?;
    ensure!(
        norito::to_bytes(&submitted)? == signed,
        "noncanonical submitted transaction frame"
    );
    submitted.verify_signature()?;
    let mut transactions = block.external_transactions();
    let actual = transactions
        .next()
        .ok_or_else(|| eyre!("expected one network transaction"))?;
    ensure!(
        transactions.next().is_none() && norito::to_bytes(actual)? == signed,
        "committed network input differs from submitted signed bytes"
    );
    let (_, output) = block
        .network_execution_output_at(0)
        .ok_or_else(|| eyre!("signed block lacks the network output for input zero"))?;
    match output.result().as_ref() {
        Ok(_) => Ok("applied"),
        Err(reason) if mode == "foreign-role-outcome" => {
            ensure!(
                matches!(reason.baseline(), Some(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted(detail)
                )) if detail == "authority cannot modify a role it does not hold"),
                "unexpected role authorization refusal {reason:?}"
            );
            Ok("rejected")
        }
        Err(reason) if mode == "zero-mint-outcome" => {
            ensure!(
                matches!(reason.baseline(), Some(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(reason))
            )) if reason.as_ref()=="asset mint amount must be non-zero"),
                "unexpected zero-mint refusal {reason:?}"
            );
            Ok("rejected")
        }
        Err(reason) if mode == "fee-custody-outcome" => {
            ensure!(
                matches!(reason.baseline(), Some(TransactionRejectionReason::Validation(
                    ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(detail))
                )) if detail.as_ref() == "insufficient fee custody balance"),
                "expected fee custody shortfall, found {reason:?}"
            );
            Ok("rejected")
        }
        Err(reason) if mode == "issuer-outcome" => {
            ensure!(
                matches!(reason.baseline(), Some(TransactionRejectionReason::Validation(
                    ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(detail))
                )) if detail.contains("requires explicit subject binding for account")
                   && subject.is_none_or(|id| detail.ends_with(&format!("for account {id}")))),
                "expected rejection for an unbound issuer-policy subject, found {reason:?}"
            );
            Ok("rejected")
        }
        Err(reason) => {
            ensure!(
                matches!(
                    reason.baseline(),
                    Some(TransactionRejectionReason::Validation(
                        ValidationFail::InstructionFailed(InstructionExecutionError::Math(
                            MathError::NotEnoughQuantity
                        ))
                    ))
                ),
                "expected a balance overdraft, found {reason:?}"
            );
            Ok("rejected")
        }
    }
}

fn genesis_parameters(bytes: &[u8]) -> Result<iroha::data_model::parameter::Parameters> {
    use iroha::data_model::parameter::Parameters;
    let block = decode_framed_signed_block(bytes)?;
    iroha::data_model::sumeragi_finality::authenticated_genesis(&block)
        .map_err(|error| eyre!("invalid signed genesis: {error}"))?;
    let mut parameters = Parameters::default();
    for transaction in block.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err(eyre!("unsupported genesis executable"));
        };
        for instruction in instructions {
            if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() {
                parameters.set_parameter(set.inner().clone());
            }
        }
    }
    Ok(parameters)
}

/// Construct direct permission and role preimages independently from sequential Rust Kura blocks.
fn grant_originals(
    source: &str,
    recipient: &str,
    wires: &[String],
) -> Result<std::collections::BTreeMap<String, String>> {
    ensure!(
        !wires.is_empty(),
        "grant history must start with a committed genesis"
    );
    use std::collections::{BTreeMap, BTreeSet};
    let subjects = [source, recipient]
        .map(|s| -> Result<_> { Ok(PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(s)?)?) });
    let [source, recipient] = subjects;
    let keys = [source?, recipient?];
    let accounts = keys.clone().map(AccountId::new);
    let mut sets = [BTreeSet::new(), BTreeSet::new()];
    let mut roles = BTreeMap::new();
    for (index, path) in wires.iter().enumerate() {
        let block = decode_framed_signed_block(&fs::read(path)?)?;
        let height = u64::try_from(index)? + 1;
        ensure!(
            block.header().height().get() == height,
            "noncontiguous grant history"
        );
        for (entry, transaction) in block.external_transactions().enumerate() {
            if block
                .network_execution_output_at(u32::try_from(entry)?)
                .ok_or_else(|| eyre!("missing network output"))?
                .1
                .result()
                .as_ref()
                .is_err()
            {
                continue;
            }
            let Executable::Instructions(instructions) = transaction.instructions() else {
                continue;
            };
            for instruction in instructions {
                if let Some(GrantBox::Permission(grant)) =
                    instruction.as_any().downcast_ref::<GrantBox>()
                {
                    if let Some(i) = accounts.iter().position(|a| a == grant.destination()) {
                        sets[i].insert(grant.object().clone());
                    }
                } else if let Some(RevokeBox::Permission(revoke)) =
                    instruction.as_any().downcast_ref::<RevokeBox>()
                {
                    if let Some(i) = accounts.iter().position(|a| a == revoke.destination()) {
                        sets[i].remove(revoke.object());
                    }
                } else if let Some(RegisterBox::Role(register)) =
                    instruction.as_any().downcast_ref::<RegisterBox>()
                {
                    let mut role = register.object().clone().build(transaction.authority());
                    role.ensure_permission_epochs(height);
                    roles.insert(role.id().clone(), role);
                } else if let Some(UnregisterBox::Role(unregister)) =
                    instruction.as_any().downcast_ref::<UnregisterBox>()
                {
                    roles.remove(unregister.object());
                } else {
                    let change = match instruction.as_any().downcast_ref::<GrantBox>() {
                        Some(GrantBox::RolePermission(g)) => {
                            Some((g.destination(), g.object(), true))
                        }
                        _ => match instruction.as_any().downcast_ref::<RevokeBox>() {
                            Some(RevokeBox::RolePermission(r)) => {
                                Some((r.destination(), r.object(), false))
                            }
                            _ => None,
                        },
                    };
                    if let Some((id, token, add)) = change {
                        let original = roles
                            .get(id)
                            .ok_or_else(|| eyre!("unknown role in grant history"))?;
                        let mut next = Role::new(id.clone(), transaction.authority().clone());
                        for existing in original.permissions().filter(|perm| *perm != token) {
                            next = next.add_permission_with_epoch(
                                existing.clone(),
                                original.permission_epoch(existing).unwrap_or_default(),
                            );
                        }
                        if add {
                            next = next.add_permission_with_epoch(token.clone(), height);
                        }
                        roles.insert(id.clone(), next.build(transaction.authority()));
                    }
                }
            }
        }
    }
    let mut result = BTreeMap::new();
    result.insert(
        "roles.bare".to_owned(),
        hex::encode(norito::codec::encode_adaptive(
            &roles.into_values().collect::<Vec<_>>(),
        )),
    );
    // The permission maps are keyed by each subject's raw Ed25519 key.
    for (key, set) in keys.iter().zip(sets) {
        let raw = key.to_bytes().1;
        result.insert(
            format!("permissions-{}.bare", hex::encode(raw)),
            hex::encode(norito::codec::encode_adaptive(&set)),
        );
    }
    Ok(result)
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut iter = env::args().skip(1).peekable();
    let shared_currency = iter.next_if(|a| a == "--fee-asset-transfers").is_some();
    if let [mode, source, recipient, wires @ ..] =
        env::args().skip(1).collect::<Vec<_>>().as_slice()
        && mode == "grant-originals"
    {
        let result = grant_originals(source, recipient, wires)?;
        println!("{}", norito::json::to_string(&result)?);
        return Ok(());
    }
    let delegate_seed = if iter.next_if(|a| a == "--delegate-seed").is_some() {
        Some(
            iter.next()
                .ok_or_else(|| eyre!("missing disposable delegate seed file"))?,
        )
    } else {
        None
    };
    let args: Vec<_> = iter.collect();
    if let [mode, config] = args.as_slice()
        && mode == "role-manager-instruction"
    {
        let config = Config::load(LoadPath::Explicit(config))?;
        let instruction = InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::role::CanManageRoles,
            config.account,
        ));
        println!("{}", norito::json::to_string(&instruction)?);
        return Ok(());
    }
    if let [mode, config, genesis_key, genesis] = args.as_slice()
        && mode == "fee-issuer-instruction"
    {
        let config = Config::load(LoadPath::Explicit(config))?;
        let public: PublicKey = fs::read_to_string(genesis_key)?.trim().parse()?;
        let policy = RootFeePolicy::from_parameters(&genesis_parameters(&fs::read(genesis)?)?)?
            .ok_or_else(|| eyre!("missing signed genesis fee policy"))?;
        let instruction: InstructionBox =
            Transfer::asset_definition(AccountId::new(public), policy.fee_asset_id, config.account)
                .into();
        println!("{}", norito::json::to_string(&instruction)?);
        return Ok(());
    }
    if let [mode, genesis, output] = args.as_slice()
        && mode == "genesis-parameters"
    {
        let parameters = genesis_parameters(&fs::read(genesis)?)?;
        fs::write(output, norito::codec::encode_adaptive(&parameters))?;
        return Ok(());
    }
    if let [mode, config, port, height, output] = args.as_slice()
        && matches!(mode.as_str(), "world" | "world-carrier")
    {
        let mut config = Config::load(LoadPath::Explicit(config))?;
        config
            .torii_api_url
            .set_port(Some(port.parse()?))
            .map_err(|()| eyre!("invalid port"))?;
        return capture_world(
            &config,
            height.parse()?,
            Path::new(output),
            mode == "world-carrier",
        )
        .await;
    }
    if let [mode, block, transaction, extra @ ..] = args.as_slice()
        && matches!(
            mode.as_str(),
            "outcome"
                | "issuer-outcome"
                | "fee-custody-outcome"
                | "zero-mint-outcome"
                | "foreign-role-outcome"
        )
    {
        let subject = match extra {
            [] => None,
            [key] if mode == "issuer-outcome" => Some(AccountId::new(PublicKey::from_bytes(
                Algorithm::Ed25519,
                &hex::decode(key)?,
            )?)),
            _ => return Err(eyre!("unexpected outcome argument")),
        };
        println!(
            "{}",
            outcome(
                &fs::read(block)?,
                &fs::read(transaction)?,
                mode,
                subject.as_ref()
            )?
        );
        return Ok(());
    }
    let (mode, config, dir, port) = match args.as_slice() {
        [mode, config, dir] => (mode, config, dir, None),
        [mode, config, dir, port]
            if matches!(
                mode.as_str(),
                "snapshot" | "originals" | "supply-snapshot" | "delegated-originals"
            ) =>
        {
            (mode, config, dir, Some(port.parse::<u16>()?))
        }
        _ => {
            return Err(eyre!(
                "usage: makoto_transfer_state setup|snapshot|transfer|rollback|drain CLIENT.toml DIRECTORY [SNAPSHOT_PORT] or outcome BLOCK TRANSACTION"
            ));
        }
    };
    let mut config = Config::load(LoadPath::Explicit(config))?;
    if let Some(port) = port {
        ensure!(
            config.torii_api_url.host_str() == Some("127.0.0.1"),
            "expected loopback network"
        );
        config
            .torii_api_url
            .set_port(Some(port))
            .map_err(|()| eyre!("invalid loopback port"))?;
    }
    let mut delegate_public_key = None;
    let delegate = if let Some(path) = delegate_seed {
        ensure!(
            config.torii_api_url.host_str() == Some("127.0.0.1"),
            "expected disposable loopback network"
        );
        let seed = fs::read(path)?;
        let key = KeyPair::from_private_key(iroha::crypto::PrivateKey::from_bytes(
            Algorithm::Ed25519,
            &seed,
        )?)?;
        let mut cfg = config.clone();
        cfg.account = AccountId::new(key.public_key().clone());
        delegate_public_key = Some(key.public_key().clone());
        cfg.key_pair = key;
        Some(Client::builder(cfg).build()?.account_client()?)
    } else {
        None
    };
    let source_public_key = config.key_pair.public_key().clone();
    let account = Client::builder(config).build()?.account_client()?;
    let dir = Path::new(dir);
    let definition = if shared_currency {
        let parameters = account.query_single(FindParameters).await?;
        RootFeePolicy::from_parameters(&parameters)?
            .ok_or_else(|| eyre!("missing root fee currency"))?
            .fee_asset_id
    } else {
        sample_definition()
    };
    let source = account.authority().clone();
    if mode == "setup-delegated" || mode == "setup-late-permissions" {
        use iroha_executor_data_model::permission::asset::{CanBurnAsset, CanMintAssetToAccount};
        let selected = delegate
            .as_ref()
            .ok_or_else(|| eyre!("missing runtime delegate"))?
            .authority()
            .clone();
        let direct = CanMintAssetToAccount {
            asset_definition: definition.clone(),
            account: selected.clone(),
        };
        let burn = CanBurnAsset {
            asset: AssetId::new(definition.clone(), source.clone()),
        };
        let role_holder = if mode == "setup-late-permissions" {
            // The Initial executor requires role membership to change a role's permissions.
            source.clone()
        } else {
            selected.clone()
        };
        let role = Role::new("sample_supply_burner".parse()?, role_holder).add_permission(burn);
        let fee = RootFeePolicy::from_parameters(&account.query_single(FindParameters).await?)?
            .ok_or_else(|| eyre!("no fee currency"))?
            .fee_asset_id;
        let setup = vec![
            Register::account(Account::new(selected.clone())).into(),
            Transfer::asset_quantity(
                AssetId::new(fee, source.clone()),
                Quantity::from(10_u32),
                selected.clone(),
            )
            .into(),
            Grant::account_permission(direct, selected.clone()).into(),
            Register::role(role).into(),
        ];
        let tx = sign(&account, setup).await?;
        account.submit_transaction_and_wait(&tx).await?;
        fs::write(
            dir.join("destination.public"),
            delegate_public_key
                .as_ref()
                .ok_or_else(|| eyre!("expected Ed25519 delegate"))?
                .to_string(),
        )?;
        return Ok(());
    }
    if matches!(
        mode.as_str(),
        "setup" | "setup-issuer" | "setup-bound-sender" | "setup-bound-both"
    ) {
        let key = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let recipient = AccountId::new(key.public_key().clone());
        let mut instructions = vec![Register::account(Account::new(recipient.clone())).into()];
        if mode != "setup" {
            use iroha::data_model::asset::{
                ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, AssetIssuerUsagePolicyV1,
            };
            let mut policy = AssetIssuerUsagePolicyV1 {
                require_subject_binding: true,
                ..AssetIssuerUsagePolicyV1::default()
            };
            if mode != "setup-issuer" {
                policy
                    .subject_bindings
                    .insert(source.clone(), Default::default());
            }
            if mode == "setup-bound-both" {
                policy
                    .subject_bindings
                    .insert(recipient.clone(), Default::default());
            }
            instructions.push(
                SetKeyValue::asset_definition(
                    definition,
                    ASSET_ISSUER_USAGE_POLICY_METADATA_KEY.parse()?,
                    iroha_primitives::json::Json::try_new(policy)?,
                )
                .into(),
            );
        }
        let tx = sign(&account, instructions).await?;
        account.submit_transaction_and_wait(&tx).await?;
        fs::write(dir.join("destination.public"), key.public_key().to_string())?;
        return Ok(());
    }
    let key: PublicKey = fs::read_to_string(dir.join("destination.public"))?.parse()?;
    let recipient = AccountId::new(key.clone());
    let asset = AssetId::new(definition.clone(), source.clone());
    if mode == "advance-permission-history" {
        for _ in 3..=64 {
            let tx = sign(
                &account,
                vec![
                    Transfer::asset_quantity(
                        asset.clone(),
                        Quantity::from(1_u32),
                        recipient.clone(),
                    )
                    .into(),
                ],
            )
            .await?;
            account.submit_transaction_and_wait(&tx).await?;
        }
        return Ok(());
    }
    if matches!(
        mode.as_str(),
        "late-revoke-direct" | "late-restore-direct" | "late-rejected-grants"
    ) {
        use iroha_executor_data_model::permission::asset::{CanBurnAsset, CanMintAssetToAccount};
        let direct = CanMintAssetToAccount {
            asset_definition: definition.clone(),
            account: recipient.clone(),
        };
        let burn = CanBurnAsset {
            asset: asset.clone(),
        };
        let role: RoleId = "sample_supply_burner".parse()?;
        let ops: Vec<InstructionBox> = match mode.as_str() {
            "late-revoke-direct" => vec![
                Revoke::account_permission(direct.clone(), recipient.clone()).into(),
                Grant::role_permission(direct, role).into(),
            ],
            "late-restore-direct" => vec![
                Grant::account_permission(direct, recipient.clone()).into(),
                Revoke::role_permission(burn, role).into(),
            ],
            _ => vec![
                Revoke::account_permission(direct, recipient.clone()).into(),
                Burn::asset_quantity(Quantity::from(1000_u32), asset).into(),
            ],
        };
        let tx = sign(&account, ops).await?;
        fs::write(dir.join(format!("{mode}.nrt")), norito::to_bytes(&tx)?)?;
        account.submit_transaction(&tx).await?;
        return Ok(());
    }

    if mode == "snapshot" || mode == "originals" || mode == "supply-snapshot" {
        let source_key = source
            .bind_signer_key(&source_public_key)
            .map_err(|_| eyre!("expected a single Ed25519 source"))?;
        ensure!(
            source_key.algorithm() == Algorithm::Ed25519,
            "expected an Ed25519 sender"
        );
        let model = account
            .query_single(FindAssetDefinitionById::new(definition.clone()))
            .await?;
        let parameters = account.query_single(FindParameters).await?;
        let policy = RootFeePolicy::from_parameters(&parameters)?
            .ok_or_else(|| eyre!("missing predecessor root fee policy"))?;
        let fee_definition = account
            .query_single(FindAssetDefinitionById::new(policy.fee_asset_id.clone()))
            .await?;
        let fee_holdings = [
            holding(
                &account,
                &AssetId::new(policy.fee_asset_id.clone(), source.clone()),
            )
            .await?,
            holding(
                &account,
                &AssetId::new(policy.fee_asset_id, recipient.clone()),
            )
            .await?,
        ];
        if mode == "originals" {
            use iroha::data_model::IntoKeyValue;
            let (asset_id, asset_value) = account
                .query_single(FindAssetById::new(asset.clone()))
                .await?
                .into_key_value();
            println!(
                "{}",
                norito::json::to_string(&norito::json!({
                    "definition": (hex::encode(norito::codec::encode_adaptive(&definition))),
                    "definition_value": (hex::encode(norito::codec::encode_adaptive(&model))),
                    "parameters_value": (hex::encode(norito::codec::encode_adaptive(&parameters))),
                    "fee_definition_value": (hex::encode(norito::codec::encode_adaptive(&fee_definition))),
                    "fee_holdings": (fee_holdings.to_vec()),
                    "fee_supply": (fee_definition.total_quantity().to_string()),
                    "source_account": (hex::encode(norito::codec::encode_adaptive(&source))),
                    "recipient_account": (hex::encode(norito::codec::encode_adaptive(&recipient))),
                    "source_asset": (hex::encode(norito::codec::encode_adaptive(&asset_id))),
                    "recipient_asset": (hex::encode(norito::codec::encode_adaptive(&AssetId::new(definition, recipient)))),
                    "source_value": (hex::encode(norito::codec::encode_adaptive(&asset_value))),
                }))?
            );
            return Ok(());
        }
        let source_balance = holding(&account, &asset).await?;
        let recipient_balance =
            holding(&account, &AssetId::new(definition.clone(), recipient)).await?;
        let mut out = norito::json!({
            "definition": (hex::encode(definition.aid_bytes())),
            "max_scale": (model.spec().scale().unwrap_or(28)),
            "fee_holdings": (fee_holdings.to_vec()),
            "fee_supply": (fee_definition.total_quantity().to_string()),
            "accounts": [
                {"key": (hex::encode(source_key.to_bytes().1)), "balance": (source_balance)},
                {"key": (hex::encode(key.to_bytes().1)), "balance": (recipient_balance)}
            ]
        });
        if mode == "supply-snapshot" {
            out.as_object_mut().expect("constructed object").insert(
                "asset_supply".into(),
                norito::json::Value::String(model.total_quantity().to_string()),
            );
        }
        println!("{}", norito::json::to_string(&out)?);
        return Ok(());
    }
    let payment = |amount| {
        InstructionBox::from(Transfer::asset_quantity(
            asset.clone(),
            amount,
            recipient.clone(),
        ))
    };
    let tx = match mode.as_str() {
        "delegated-mint" | "delegated-burn" | "delegated-overdraw" => {
            let who = delegate
                .as_ref()
                .ok_or_else(|| eyre!("missing disposable delegate"))?;
            ensure!(
                who.authority() == &recipient && recipient != source,
                "unexpected grant subject"
            );
            let instruction = if mode == "delegated-mint" {
                InstructionBox::from(Mint::asset_quantity(
                    Quantity::from(7_u32),
                    AssetId::new(definition.clone(), recipient.clone()),
                ))
            } else {
                InstructionBox::from(Burn::asset_quantity(
                    Quantity::from(if mode == "delegated-overdraw" {
                        1000_u32
                    } else {
                        3
                    }),
                    asset.clone(),
                ))
            };
            sign(who, vec![instruction]).await?
        }
        "mint" | "zero-mint" => {
            ensure!(
                model_owner(&account, &definition).await? == source,
                "expected definition owner"
            );
            let q = if mode == "mint" { 7_u32 } else { 0 };
            sign(
                &account,
                vec![
                    Mint::asset_quantity(
                        Quantity::from(q),
                        AssetId::new(definition.clone(), recipient.clone()),
                    )
                    .into(),
                ],
            )
            .await?
        }
        "burn" | "burn-overdraw" => {
            let q = if mode == "burn" { 3_u32 } else { 1000 };
            sign(
                &account,
                vec![Burn::asset_quantity(Quantity::from(q), asset.clone()).into()],
            )
            .await?
        }
        "mint-burn-rollback" => {
            let excessive = if shared_currency {
                let available = account
                    .query_single(FindAssetById::new(asset.clone()))
                    .await?
                    .value()
                    .clone();
                available.checked_add(&Quantity::from(1_u32))?
            } else {
                Quantity::from(1000_u32)
            };
            sign(
                &account,
                vec![
                    Mint::asset_quantity(
                        Quantity::from(9_u32),
                        AssetId::new(definition.clone(), recipient.clone()),
                    )
                    .into(),
                    Burn::asset_quantity(excessive, asset.clone()).into(),
                ],
            )
            .await?
        }
        "transfer" => sign(&account, vec![payment(Quantity::from(7_u32))]).await?,
        "rollback" => {
            sign(
                &account,
                vec![
                    payment(Quantity::from(2_u32)),
                    payment(Quantity::from(1000_u32)),
                ],
            )
            .await?
        }
        "drain" => {
            sign(
                &account,
                vec![payment("0.125".parse()?), payment("92.875".parse()?)],
            )
            .await?
        }
        "mint-burn-fee-rollback" | "burn-fee-exact" if shared_currency => {
            let available = account
                .query_single(FindAssetById::new(asset.clone()))
                .await?
                .value()
                .clone();
            let burn =
                |quantity| InstructionBox::from(Burn::asset_quantity(quantity, asset.clone()));
            if mode == "mint-burn-fee-rollback" {
                let mint = Mint::asset_quantity(
                    Quantity::from(9_u32),
                    AssetId::new(definition.clone(), recipient.clone()),
                );
                sign(&account, vec![mint.into(), burn(available)]).await?
            } else {
                let quote = sign(&account, vec![burn(available.clone())]).await?;
                let [limit] = quote.fee_payment_intent().charge_limits() else {
                    return Err(eyre!("expected one burn fee"));
                };
                let tx = sign(
                    &account,
                    vec![burn(available.checked_sub(&limit.max_amount)?)],
                )
                .await?;
                ensure!(
                    matches!(tx.fee_payment_intent().charge_limits(),[next] if next.max_amount==limit.max_amount),
                    "fee changed for exact burn"
                );
                tx
            }
        }
        "fee-overdraw" | "fee-near-drain" | "fee-full-drain" | "fee-exact" if shared_currency => {
            let available = account
                .query_single(FindAssetById::new(asset.clone()))
                .await?
                .value()
                .clone();
            match mode.as_str() {
                "fee-overdraw" => {
                    sign(
                        &account,
                        vec![payment(Quantity::from(2_u32)), payment(available)],
                    )
                    .await?
                }
                "fee-near-drain" => {
                    let residual = "0.00001".parse()?;
                    let tx =
                        sign(&account, vec![payment(available.checked_sub(&residual)?)]).await?;
                    ensure!(
                        matches!(tx.fee_payment_intent().charge_limits(), [limit] if limit.max_amount > residual),
                        "fee must exceed the residual"
                    );
                    tx
                }
                "fee-full-drain" => sign(&account, vec![payment(available)]).await?,
                _ => {
                    let preliminary = sign(&account, vec![payment(available.clone())]).await?;
                    let [limit] = preliminary.fee_payment_intent().charge_limits() else {
                        return Err(eyre!("expected one governed fee charge"));
                    };
                    let fee = &limit.max_amount;
                    let tx = sign(&account, vec![payment(available.checked_sub(fee)?)]).await?;
                    ensure!(
                        matches!(tx.fee_payment_intent().charge_limits(), [limit] if limit.max_amount == *fee),
                        "fee changed while signing the exact spend"
                    );
                    tx
                }
            }
        }
        _ => return Err(eyre!("unknown transfer scenario")),
    };
    fs::write(dir.join(format!("{mode}.nrt")), norito::to_bytes(&tx)?)?;
    // Inclusion and the terminal execution result are independently read from all four Kura stores.
    delegate
        .as_ref()
        .unwrap_or(&account)
        .submit_transaction(&tx)
        .await?;
    if shared_currency || delegate.is_some() {
        let [limit] = tx.fee_payment_intent().charge_limits() else {
            return Err(eyre!("expected a single fee quote"));
        };
        println!("{}", limit.max_amount);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_originals_require_a_contiguous_history() -> Result<()> {
        let key = hex::encode(
            KeyPair::random_with_algorithm(Algorithm::Ed25519)
                .public_key()
                .to_bytes()
                .1,
        );
        assert!(grant_originals(&key, &key, &[]).is_err());
        let dir = tempfile::tempdir()?;
        let genesis = dir.path().join("genesis.wire");
        let second = dir.path().join("second.wire");
        fs::write(
            &genesis,
            include_bytes!("../../../fixtures/core/first_release_history/block-1.wire"),
        )?;
        fs::write(
            &second,
            include_bytes!("../../../fixtures/core/first_release_history/block-2.wire"),
        )?;
        let first = genesis.to_string_lossy().into_owned();
        let next = second.to_string_lossy().into_owned();
        assert!(grant_originals(&key, &key, std::slice::from_ref(&next)).is_err());
        let values = grant_originals(&key, &key, &[first, next])?;
        assert_eq!(
            values[&format!("permissions-{key}.bare")],
            "0000000000000000"
        );
        assert!(values.contains_key("roles.bare"));
        Ok(())
    }
    #[test]
    fn localnet_sample_address_is_global_and_stable() {
        let definition = sample_definition();
        assert_eq!(
            hex::encode(definition.aid_bytes()),
            "e35d839efea4489da55fe37748a49e0e"
        );
    }

    #[test]
    fn signed_genesis_recovers_the_original_root_fee_policy() -> Result<()> {
        let original = include_bytes!("../../../fixtures/core/first_release_history/block-1.wire");
        let parameters = genesis_parameters(original)?;
        ensure!(
            RootFeePolicy::from_parameters(&parameters)?.is_some(),
            "missing original fee policy"
        );
        assert!(genesis_parameters(&original[1..]).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn world_capture_requires_a_local_validator_before_reading_or_writing() -> Result<()> {
        use iroha::crypto::ExposedPrivateKey;

        let key = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let public_key = key.public_key().to_string();
        let private_key = ExposedPrivateKey(key.private_key().clone()).to_string();
        let settings = toml::toml! {
            chain = "makoto-local-observer"
            network_id = "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
            torii_url = "https://example.invalid/"
            [account]
            chain_discriminant = 753
            public_key = public_key
            private_key = private_key
        };
        let config = Config::load_table("client.toml", settings)?;
        let work = tempfile::tempdir()?;
        let output = work.path().join("world.nrt");
        let error = capture_world(&config, 2, &output, false).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("expected disposable loopback validator")
        );
        assert!(!output.exists());
        Ok(())
    }

    #[test]
    fn malformed_block_cannot_supply_an_outcome() {
        assert!(outcome(b"not a block", &[], "outcome", None).is_err());
    }
}
