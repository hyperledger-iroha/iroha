//! Torii contract manifest endpoints: bytecode deploy wraps ISIs and GET reads the derived on-chain manifest.
use ivm_abi::error::{VmErrorRef, VmTrap};
#[path = "support/contract_deployment.rs"]
mod contract_deployment;
#[path = "contracts/ivm_proved.rs"]
mod ivm_proved;
use contract_deployment::contract_deployment_instructions;
pub(crate) use contract_deployment::{
    contract_alias_management_permission, deploy_contract_locally_signed,
    deploy_contract_locally_signed_with_registration,
};
use eyre::{Result, eyre};
use integration_tests::{manifest::ManifestEncodingBudget, sandbox};
use iroha::collections::{Collection, ListQuery};
use iroha::crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha::data_model::prelude::*;
use iroha::data_model::{
    isi::smart_contract_code::{
        AcceptContractOwnership, ActivateContractInstance, DeactivateContractInstance,
        OfferContractOwnership, SetContractParliamentDelegation,
    },
    parameter::{
        CustomParameter, CustomParameterId, SumeragiParameter,
        system::{ConsensusHandshakeMetadata, SumeragiConsensusMode, consensus_metadata},
    },
    smart_contract::{ContractAddress, ContractLifecycleOwnerV1},
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    governance::CanEnactGovernance,
    smart_contract::CanManageSmartContractCode,
};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_model_base::topology::DataSpaceId;
use iroha_sumeragi::availability::recommended_data_availability_layout;
use iroha_test_network::{NetworkBuilder, read_on_dedicated_thread};
use reqwest::StatusCode;
use std::time::{Duration, Instant};
use std::{num::NonZeroU64, str::FromStr as _};
fn minimal_contract_artifact() -> Vec<u8> {
    kotodama_lang::compiler::Compiler::new()
        .compile_source("seiyaku TestContract { view fn main() authorize(anyone) { () } }")
        .expect("compile the minimal contract with its canonical callable table")
}

#[test]
fn minimal_contract_artifact_binds_unit_entrypoint_to_canonical_callable() {
    let artifact = minimal_contract_artifact();
    let verified = ivm::verify_contract_artifact(&artifact).expect("admit minimal contract");
    assert_eq!(verified.metadata.abi_version, 1);
    assert_eq!(verified.profile, ivm::IvmProfileId::C10_ABI_V1);
    assert_eq!(verified.metadata.mode, 0);
    assert_eq!(verified.metadata.max_cycles, 0);
    let literal_section = verified.literal_section();
    let mut interface = verified.contract_interface;
    assert_eq!(interface.seiyaku_name, "TestContract");
    assert_eq!(interface.entrypoints.len(), 1);
    let entrypoint = &interface.entrypoints[0];
    assert_eq!(entrypoint.name, "main");
    assert_eq!(
        entrypoint.kind,
        iroha_data_model::smart_contract::manifest::EntryPointKind::View
    );
    assert!(entrypoint.params.is_empty());
    assert_eq!(entrypoint.return_type.as_deref(), Some("()"));
    assert_eq!(
        entrypoint.authorization,
        iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone
    );
    assert!(interface.permissions.is_empty());
    assert_eq!(interface.callables.len(), 1);
    let callable = &interface.callables[0];
    assert_eq!(callable.entry_pc, entrypoint.entry_pc);
    assert_ne!(callable.entry_pc, 0, "raw entry must not dispatch main");
    assert!(callable.validate());
    assert_eq!(callable.arguments, ivm::call::CallSchemaV1::empty());
    assert_eq!(callable.results, ivm::call::CallSchemaV1::unit());

    // Preserve all remaining compiler sections while removing only the
    // authenticated callable descriptor; admission must reject that omission.
    // The shorter CNTR section changes the literal table's alignment padding.
    let section_end = verified.header_len + interface.encode_section().len();
    interface.callables.clear();
    let mut missing_callable = artifact[..verified.header_len].to_vec();
    missing_callable.extend_from_slice(&interface.encode_section());
    if let Some(literals) = literal_section {
        let literal_start = missing_callable.len() + literals.start - section_end;
        missing_callable.extend_from_slice(&artifact[section_end..literals.data_end]);
        let post_pad = (4 - (missing_callable.len() - verified.header_len) % 4) % 4;
        missing_callable[literal_start + 8..literal_start + 12].copy_from_slice(
            &u32::try_from(post_pad)
                .expect("literal padding is at most three bytes")
                .to_le_bytes(),
        );
        missing_callable.resize(missing_callable.len() + post_pad, 0);
        missing_callable.extend_from_slice(&artifact[verified.code_offset..]);
    } else {
        missing_callable.extend_from_slice(&artifact[section_end..]);
    }
    let parsed = ivm::ProgramMetadata::parse(&missing_callable)
        .expect("negative fixture must retain valid metadata and literal alignment");
    assert_eq!(
        &missing_callable[parsed.code_offset..],
        &artifact[verified.code_offset..],
        "removing a callable descriptor must preserve the original executable"
    );
    let error = ivm::verify_contract_artifact(&missing_callable)
        .expect_err("public entrypoints require their canonical callable descriptors");
    assert!(
        error.to_string().contains(
            "CNTR callable descriptors must cover exactly every entrypoint and direct-call root"
        ),
        "unexpected admission error: {error}"
    );
}

// The 200-entry probe uses ordinary execution. Its caller signs the gas budget
// for state writes and paginated reads. Only ZK artifacts declare a trace bound.
pub(super) const CONTRACT_STATE_PROBE_GAS_LIMIT: u64 = 10_000_000;

// Proposal selection reserves the full signed call bound. Grant this isolated
// workload the same block budget in genesis, without changing node defaults.
pub(super) fn contract_probe_block_gas_parameter() -> Parameter {
    Parameter::Custom(CustomParameter::new(
        CustomParameterId::new(
            "ivm_gas_limit_per_block"
                .parse()
                .expect("canonical block gas parameter name"),
        ),
        iroha_primitives::json::Json::new(CONTRACT_STATE_PROBE_GAS_LIMIT),
    ))
}

#[test]
fn contract_v1_probe_block_gas_budget_matches_signed_call_limit() {
    let parameter = contract_probe_block_gas_parameter();
    let encoded = norito::to_bytes(&parameter).expect("encode governed block gas parameter");
    let decoded: Parameter =
        norito::decode_from_bytes(&encoded).expect("decode governed block gas parameter");
    assert_eq!(decoded, parameter);
    let Parameter::Custom(custom) = decoded else {
        panic!("the block gas budget must use the canonical custom parameter");
    };
    assert_eq!(custom.id().name().as_ref(), "ivm_gas_limit_per_block");
    assert_eq!(
        custom.payload().get(),
        "10000000",
        "canonical numeric u64 JSON"
    );
    let budget: u64 = norito::json::from_str(custom.payload().get())
        .expect("block gas budget must decode as u64");
    assert!(budget > 0);
    assert_eq!(budget, CONTRACT_STATE_PROBE_GAS_LIMIT);
}

fn contract_state_probe_artifact() -> Vec<u8> {
    let src = r#"
seiyaku ContractStateProbe { import permission "CanEnactGovernance" as CanEnactGovernance;
  error enum ProbeError {
    NotInitialized = 1;
    WrongValue = 2
  }

  struct Receipt { int recipient; int amount; () memo; }

  state int Initialized;
  state int StoredValue;
  state int probe_readback;
  state () Marker;
  state Result<(), ProbeError> Outcome;
  state StateMap<int, int> Entries;
  const int PAGE_SIZE = 32 * 2;

  fn paginated_sum() -> int {
    var Option<StateCursor<int>> cursor = Option::none;
    var sum = 0;
    for iteration in range(4) {
      let page = Entries.page(after: cursor, limit: PAGE_SIZE);
      for (key, value) in page.items { sum += value; }
      cursor = page.next;
    }
    return sum;
  }

  kotoage fn main() authorize(CanEnactGovernance) -> int {
    return 0;
  }

  fn initialize_impl() {
    Initialized = 1;
    StoredValue = 7;
    probe_readback = 0;
    Marker = ();
    Outcome = Result::ok(());
  }

  hajimari() {
    initialize_impl();
  }

  kotoage fn verify() authorize(CanEnactGovernance) {
    require(Initialized == 1, ProbeError::NotInitialized);
    require(Marker == (), ProbeError::WrongValue);
    match Outcome {
      Result::ok(value) => { require(value == (), ProbeError::WrongValue); },
      Result::err(_) => { require(false, ProbeError::WrongValue); },
    };
    var List<int, 1> values = [StoredValue];
    match values.try_push(99) {
      Result::ok(_) => { require(false, ProbeError::WrongValue); },
      Result::err(failure) => {
        require(failure == ListError::CapacityExceeded, ProbeError::WrongValue);
      },
    };
    values.set(index: 0, value: StoredValue);
    let Receipt { amount, recipient: payee, memo: _ } =
      Receipt { amount: StoredValue, recipient: 2, memo: () };
    require(amount == 7 && payee == 2 && values.len() == 1, ProbeError::WrongValue);
    let rounded = decimal::from_int(amount).mul_div_round(
      multiplier: 2.0, divisor: 3.0, scale: 2, mode: Rounding::floor);
    require(rounded == 4.66, ProbeError::WrongValue);
    for index in range(200) { Entries[index] = index; }
    require(paginated_sum() == 19900, ProbeError::WrongValue);
    probe_readback = StoredValue;
  }

  view fn readback() authorize(anyone) -> int {
    require(Marker == (), ProbeError::WrongValue);
    match Outcome {
      Result::ok(value) => { require(value == (), ProbeError::WrongValue); },
      Result::err(_) => { require(false, ProbeError::WrongValue); },
    };
    require(paginated_sum() == 19900, ProbeError::WrongValue);
    return probe_readback;
  }
}
"#;
    kotodama_lang::compiler::Compiler::new()
        .compile_source(src)
        .expect("compile contract-state probe program")
}
pub(super) fn contract_probe_call_intent(
    artifact: &[u8],
    contract_address: &ContractAddress,
    contract_alias: &iroha_data_model::smart_contract::ContractAlias,
    entrypoint: &str,
) -> Result<iroha::client::ContractCallDraftIntent> {
    let verified = ivm::verify_contract_artifact(artifact)
        .map_err(|error| eyre!("verify contract probe artifact: {error}"))?;
    let descriptor = verified
        .contract_interface
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == entrypoint)
        .ok_or_else(|| eyre!("contract probe entrypoint `{entrypoint}` is missing"))?;
    if !descriptor.params.is_empty() || descriptor.argument_schema.is_some() {
        return Err(eyre!(
            "contract probe `{entrypoint}` must have no arguments"
        ));
    }
    let mut metadata = Metadata::default();
    for (key, value) in [
        ("contract_address", contract_address.to_string()),
        ("contract_code_hash", verified.code_hash.to_string()),
        ("contract_alias", contract_alias.to_string()),
        ("contract_entrypoint", entrypoint.to_owned()),
    ] {
        metadata.insert(
            Name::from_str(key)?,
            iroha_primitives::json::Json::new(value),
        );
    }
    Ok(iroha::client::ContractCallDraftIntent {
        invocation: iroha_data_model::transaction::executable::ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: verified.code_hash,
            entrypoint: entrypoint.to_owned(),
            arguments: None,
        },
        metadata,
    })
}

// A detached transaction may carry a different key in its body. Authenticate
// the exact POST with the HTTP account's key on both call and view routes.
fn signed_contract_post(
    http: &reqwest::Client,
    client: &iroha::client::Client,
    path: &str,
    request: &norito::json::Value,
    nonce_prefix: &str,
) -> Result<reqwest::RequestBuilder> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    };
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
    };
    use std::sync::atomic::{AtomicU64, Ordering};
    static NONCE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let body = norito::json::to_vec(request)?;
    let url = client.endpoint().join(path)?;
    let timestamp_ms: u64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let nonce = format!(
        "{nonce_prefix}-{timestamp_ms}-{}",
        NONCE_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    );
    let message = canonical_network_request_signature_message(
        client.network_id(),
        &iroha::http::Method::POST,
        &url,
        &body,
        timestamp_ms,
        &nonce,
    )?;
    let signer = client.key_pair();
    let signature = iroha_crypto::Signature::try_new(signer.private_key(), &message)?;
    Ok(http
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header(
            HEADER_ACCOUNT,
            canonical_request_account_header_value(client.account())?,
        )
        .header(
            HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(signer.public_key())?,
        )
        .header(
            HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            HEADER_TIMESTAMP_MS,
            canonical_request_timestamp_header_value(timestamp_ms)?,
        )
        .header(HEADER_NONCE, nonce)
        .body(body))
}

fn contract_http_fixture() -> Result<iroha::config::Config> {
    use iroha_test_samples::{BOB_ID, BOB_KEYPAIR};

    Ok(iroha::config::Config {
        chain: "contract-http-auth".into(),
        network_id: iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"contract-http-auth"),
        )),
        key_pair: BOB_KEYPAIR.clone(),
        account: BOB_ID.clone(),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
        torii_api_url: "http://127.0.0.1/".parse()?,
        torii_request_timeout: Duration::from_secs(10),
        basic_auth: None,
        api_token: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: Default::default(),
        sorafs_rollout_phase: Default::default(),
    })
}

#[test]
fn contract_posts_bind_one_http_signer_independently_of_transaction_fields() -> Result<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use iroha_test_samples::{ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
        HEADER_WITNESS, Method, canonical_network_request_signature_message,
        canonical_public_key_header_value,
    };

    let client = iroha::client::Client::builder(contract_http_fixture()?).build()?;
    let http = reqwest::Client::new();
    for path in [
        "v1/contracts/call",
        "v1/contracts/view",
        "v1/contracts/view/batch",
    ] {
        let payload = norito::json!({
            "public_key_hex": (hex::encode(ALICE_KEYPAIR.public_key().to_bytes().1)),
        });
        let request =
            signed_contract_post(&http, &client, path, &payload, "contract-test")?.build()?;
        let headers = request.headers();
        for name in [
            HEADER_ACCOUNT,
            HEADER_PUBLIC_KEY,
            HEADER_SIGNATURE,
            HEADER_TIMESTAMP_MS,
            HEADER_NONCE,
        ] {
            assert_eq!(headers.get_all(name).iter().count(), 1, "{name}");
        }
        assert!(!headers.contains_key(HEADER_WITNESS));
        assert_eq!(
            headers[HEADER_ACCOUNT].to_str()?,
            BOB_ID.to_canonical_hex()?
        );
        assert_eq!(
            headers[HEADER_PUBLIC_KEY].to_str()?,
            canonical_public_key_header_value(BOB_KEYPAIR.public_key())?
        );
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.url().path(), format!("/{path}"));
        let body = norito::json::to_vec(&payload)?;
        assert_eq!(
            request.body().and_then(reqwest::Body::as_bytes),
            Some(body.as_slice())
        );
        let message = canonical_network_request_signature_message(
            client.network_id(),
            &Method::POST,
            &request.url().path().parse()?,
            &body,
            headers[HEADER_TIMESTAMP_MS].to_str()?.parse()?,
            headers[HEADER_NONCE].to_str()?,
        )?;
        let signature = iroha_crypto::Signature::from_bytes(
            &STANDARD.decode(headers[HEADER_SIGNATURE].as_bytes())?,
        );
        signature.verify(BOB_KEYPAIR.public_key(), &message)?;
        assert!(
            signature
                .verify(ALICE_KEYPAIR.public_key(), &message)
                .is_err()
        );
    }
    Ok(())
}

// Exercise the real detached endpoint once, after the SDK validates the exact
// unsigned draft. The request-account signature and transaction signature have
// separate owners; only their public fields cross HTTP.
async fn submit_contract_probe_detached(
    client: &iroha::blocking::Client,
    contract_alias: &iroha_data_model::smart_contract::ContractAlias,
    intent: &iroha::client::ContractCallDraftIntent,
    gas_limit: u64,
) -> Result<norito::json::Value> {
    use base64::Engine as _;
    assert_eq!(intent.invocation.entrypoint, "verify");
    assert!(intent.invocation.arguments.is_none());
    let prepared = client
        .account_client()
        .post_contract_call_json(
            &iroha_test_samples::ALICE_ID,
            None,
            None,
            Some(contract_alias),
            "verify",
            None,
            None,
            None,
            None,
            &FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(gas_limit)),
            intent,
        )
        .await?;
    let payload_b64 = prepared["transaction_payload_b64"]
        .as_str()
        .ok_or_else(|| eyre!("validated detached draft has no payload"))?;
    let payload_bytes = base64::engine::general_purpose::STANDARD.decode(payload_b64)?;
    assert_eq!(
        base64::engine::general_purpose::STANDARD.encode(&payload_bytes),
        payload_b64
    );
    let builder = TransactionBuilder::decode_payload(&payload_bytes)?;
    assert_eq!(builder.encode_payload(), payload_bytes);
    let signing_message_b64 = prepared["signing_message_b64"]
        .as_str()
        .ok_or_else(|| eyre!("validated detached draft has no signing message"))?;
    let signing_message = base64::engine::general_purpose::STANDARD.decode(signing_message_b64)?;
    assert_eq!(
        base64::engine::general_purpose::STANDARD.encode(&signing_message),
        signing_message_b64
    );
    assert_eq!(signing_message, builder.payload_hash_bytes());
    let transaction_signature = iroha_crypto::Signature::try_new(
        iroha_test_samples::ALICE_KEYPAIR.private_key(),
        &signing_message,
    )?;
    let signed = builder.clone().try_build_with_signature(
        transaction_signature.clone(),
        iroha_test_samples::ALICE_KEYPAIR.public_key(),
    )?;
    signed.verify_signature()?;
    assert_eq!(signed.payload(), builder.payload());
    assert_eq!(
        TransactionBuilder::from_payload(signed.payload().clone())?.encode_payload(),
        payload_bytes
    );
    let tx_hash_hex = hex::encode(signed.hash().as_ref());
    let entrypoint_hash_hex = hex::encode(signed.hash_as_entrypoint().as_ref());
    let request = norito::json!({
        "authority": (iroha_test_samples::ALICE_ID.clone()),
        "public_key_hex": (hex::encode(iroha_test_samples::ALICE_KEYPAIR.public_key().to_bytes().1)),
        "signature_b64": (base64::engine::general_purpose::STANDARD.encode(transaction_signature.payload())),
        "transaction_payload_b64": payload_b64,
        "contract_alias": (contract_alias.clone()),
        "entrypoint": "verify",
        "creation_time_ms": (builder.payload().creation_time_ms),
        "transaction_ttl_ms": (prepared["transaction_ttl_ms"].clone()),
        "fee_payment": (builder.payload().fee_payment.clone()),
    });
    assert!(request.get("private_key").is_none());
    // Keep the existing integration HTTP timeout. Disable redirect/retry so this
    // signed POST cannot become an unobserved second submission.
    let http = reqwest::Client::builder()
        .timeout(integration_tests::http::request_timeout())
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()?;
    let (status, actual) =
        post_signed_contract_request(&http, client, "v1/contracts/call", request).await?;
    if status != StatusCode::OK {
        return Err(eyre!(
            "detached contract verify returned {status}: {actual:?}"
        ));
    }
    let root_fields = [
        "ok",
        "submitted",
        "dataspace",
        "contract_address",
        "code_hash_hex",
        "abi_hash_hex",
        "creation_time_ms",
        "transaction_ttl_ms",
        "tx_hash_hex",
        "pipeline_status",
        "entrypoint_hash_hex",
        "transaction_payload_b64",
        "signing_message_b64",
        "entrypoint",
        "operation_receipt",
    ];
    let receipt_fields = [
        "operation_kind",
        "status",
        "transport",
        "dataspace",
        "contract_alias",
        "contract_address",
        "code_hash_hex",
        "abi_hash_hex",
        "tx_hash_hex",
        "entrypoint",
        "entrypoint_hash_hex",
        "gas_limit",
        "gas_used",
        "fee_payment",
        "payload_digest_hex",
    ];
    for (object, fields) in [
        (actual.as_object(), root_fields.as_slice()),
        (
            actual["operation_receipt"].as_object(),
            receipt_fields.as_slice(),
        ),
    ] {
        let object = object
            .ok_or_else(|| eyre!("detached contract response must contain closed objects"))?;
        assert_eq!(object.len(), fields.len());
        for field in fields {
            assert!(
                object.contains_key(*field),
                "missing response field {field}"
            );
        }
    }
    let mut expected = prepared;
    let object = expected
        .as_object_mut()
        .expect("SDK-validated closed prepare response");
    object.insert("submitted".to_owned(), true.into());
    object.insert("tx_hash_hex".to_owned(), tx_hash_hex.clone().into());
    object.insert(
        "entrypoint_hash_hex".to_owned(),
        entrypoint_hash_hex.clone().into(),
    );
    object.insert(
        "transaction_payload_b64".to_owned(),
        norito::json::Value::Null,
    );
    object.insert("signing_message_b64".to_owned(), norito::json::Value::Null);
    object.insert("pipeline_status".to_owned(), norito::json::Value::Null);
    let receipt = object
        .get_mut("operation_receipt")
        .and_then(norito::json::Value::as_object_mut)
        .expect("SDK-validated closed receipt");
    receipt.insert("status".to_owned(), "submitted".into());
    receipt.insert("tx_hash_hex".to_owned(), tx_hash_hex.into());
    receipt.insert("entrypoint_hash_hex".to_owned(), entrypoint_hash_hex.into());
    assert_eq!(
        actual, expected,
        "detached submit must preserve every exact draft binding and only advance submission fields"
    );
    Ok(actual)
}

fn contract_probe_call_observation(
    entrypoint: &str,
    transaction_hash: &str,
    unix_time_ms: u128,
) -> Result<String> {
    if !matches!(entrypoint, "hajimari" | "verify")
        || transaction_hash.len() != 64
        || !transaction_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || unix_time_ms == 0
    {
        return Err(eyre!(
            "contract probe observation requires an exact public stage/hash/timestamp"
        ));
    }
    Ok(format!(
        "KOTODAMA_CONTRACT_CALL stage={entrypoint} hash={transaction_hash} unix_time_ms={unix_time_ms}"
    ))
}

fn contract_probe_genesis_registration(
    artifact: &[u8],
    encoding: &ManifestEncodingBudget,
) -> Result<Vec<InstructionBox>> {
    use iroha_data_model::isi::smart_contract_code::{
        RegisterSmartContractBytes, RegisterSmartContractCode,
    };
    let registrar_key = &iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR;
    let registrar = AccountId::new(registrar_key.public_key().clone());
    let verified = ivm::verify_contract_artifact(artifact)
        .map_err(|error| eyre!("verify genesis contract probe artifact: {error}"))?;
    let manifest = verified
        .manifest
        .try_signed(
            encoding.context(),
            encoding.max_frame_bytes(),
            registrar_key,
        )
        .map_err(|error| eyre!("sign genesis contract probe manifest: {error}"))?;
    let permission: Permission = CanManageSmartContractCode.into();
    Ok(vec![
        Grant::account_permission(permission, registrar).into(),
        RegisterSmartContractBytes {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                verified.code_hash,
            ),
            code: artifact.to_vec(),
        }
        .into(),
        {
            let scoped_manifest = manifest;
            RegisterSmartContractCode {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    scoped_manifest
                        .code_hash
                        .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
                ),
                manifest: scoped_manifest,
            }
        }
        .into(),
    ])
}

#[test]
fn contract_v1_deployment_grants_only_the_exact_hajimari_invocation() {
    use iroha_data_model::isi::smart_contract_code::CommitContractDeployment;
    use iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint;

    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"contract-probe-deployment-grant",
    )));
    let address = |nonce| {
        ContractAddress::derive(
            &network,
            &iroha_test_samples::ALICE_ID,
            nonce,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        )
        .expect("derive exact fixture address")
    };
    let contract_address = address(0);
    let commit = CommitContractDeployment {
        expected_deploy_nonce: 0,
        contract_address: contract_address.clone(),
        code_hash: Hash::new(b"exact-probe-artifact"),
        contract_alias: iroha_data_model::smart_contract::ContractAlias::from_components(
            "contract_state_probe",
            None,
            "universal",
        )
        .expect("probe alias"),
        lease_expiry_ms: None,
        expected_previous_contract_address: None,
    };
    let exact: Permission = CanInvokeContractEntrypoint {
        contract: contract_address.clone(),
        entrypoint: "hajimari".to_owned(),
    }
    .into();
    let expected: Vec<InstructionBox> = vec![
        commit.clone().into(),
        Grant::account_permission(exact.clone(), iroha_test_samples::ALICE_ID.clone()).into(),
    ];
    let actual =
        contract_deployment_instructions(commit.clone(), Some(&iroha_test_samples::ALICE_ID));
    assert_eq!(
        actual, expected,
        "Commit must precede the exact Alice hook grant"
    );
    assert_eq!(
        contract_deployment_instructions(commit.clone(), None),
        vec![InstructionBox::from(commit)],
        "other deployment fixtures retain their original instructions",
    );
    for (permission, grantee) in [
        (
            CanInvokeContractEntrypoint {
                contract: address(1),
                entrypoint: "hajimari".to_owned(),
            }
            .into(),
            iroha_test_samples::ALICE_ID.clone(),
        ),
        (
            CanInvokeContractEntrypoint {
                contract: contract_address,
                entrypoint: "verify".to_owned(),
            }
            .into(),
            iroha_test_samples::ALICE_ID.clone(),
        ),
        (exact, iroha_test_samples::BOB_ID.clone()),
        (
            Permission::new(
                "CanInvokeContractEntrypoint".to_owned(),
                iroha_primitives::json::Json::new(()),
            ),
            iroha_test_samples::ALICE_ID.clone(),
        ),
    ] {
        let wrong: InstructionBox = Grant::account_permission(permission, grantee).into();
        assert_ne!(
            actual[1], wrong,
            "a different identity or unscoped token is not the hook grant"
        );
    }
    let mut reversed = expected;
    reversed.reverse();
    assert_ne!(
        actual, reversed,
        "grant order is part of the fixture contract"
    );
}

#[test]
fn contract_v1_alias_permission_is_exact() {
    for name in [
        "contract_state_probe",
        "owner_lifecycle_four_peer",
        "deploy_test",
        "dynamic_access_counter",
    ] {
        let permission = contract_alias_management_permission(name);
        let AccountAliasPermissionScope::Alias(alias) = permission.scope else {
            panic!("contract fixture must not receive a domain- or dataspace-wide alias grant");
        };
        assert_eq!(alias.canonical_text(), format!("{name}@universal"));
        assert_eq!(
            alias.dataspace_id,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL
        );
    }
}

#[test]
fn contract_v1_genesis_registration_preserves_artifact_and_registrar() {
    use iroha_data_model::isi::smart_contract_code::{
        RegisterSmartContractBytes, RegisterSmartContractCode,
    };
    let encoding = ManifestEncodingBudget::new().expect("admit fixture manifest budget");
    let artifact = contract_state_probe_artifact();
    let verified = ivm::verify_contract_artifact(&artifact).expect("verify probe artifact");
    let registrar_key = &iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR;
    let registrar = AccountId::new(registrar_key.public_key().clone());
    let permission: Permission = CanManageSmartContractCode.into();
    let expected: Vec<InstructionBox> = vec![
        Grant::account_permission(permission, registrar).into(),
        RegisterSmartContractBytes {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                verified.code_hash,
            ),
            code: artifact.clone(),
        }
        .into(),
        {
            let scoped_manifest = verified
                .manifest
                .try_signed(
                    encoding.context(),
                    encoding.max_frame_bytes(),
                    registrar_key,
                )
                .expect("sign manifest");
            RegisterSmartContractCode {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    scoped_manifest
                        .code_hash
                        .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
                ),
                manifest: scoped_manifest,
            }
        }
        .into(),
    ];
    let actual =
        contract_probe_genesis_registration(&artifact, &encoding).expect("genesis registration");
    assert_eq!(
        actual, expected,
        "permission must precede exact bytes and signed manifest"
    );
    let registered = actual[2]
        .as_any()
        .downcast_ref::<RegisterSmartContractCode>()
        .expect("signed manifest instruction");
    let signed = registered.manifest();
    let provenance = signed.provenance.as_ref().expect("registrar provenance");
    provenance
        .signature
        .verify(
            registrar_key.public_key(),
            &signed
                .signature_payload_bytes(encoding.context(), encoding.max_frame_bytes())
                .expect("bounded canonical signature payload"),
        )
        .expect("canonical manifest signature must verify");
    assert_eq!(signed.code_hash, Some(verified.code_hash));
    assert_eq!(signed.abi_hash, Some(verified.abi_hash));
    assert!(contract_probe_genesis_registration(b"not a contract artifact", &encoding).is_err());
}

#[test]
fn contract_v1_probe_refuses_unselected_host_policies() {
    use kotodama_lang::compiler::{Compiler, CompilerOptions};

    let encoding = ManifestEncodingBudget::new().expect("admit fixture manifest budget");
    let address = ContractAddress::derive(
        &NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"contract-probe-policy-network",
        ))),
        &iroha_test_samples::ALICE_ID,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "contract_policy_probe",
        None,
        "universal",
    )
    .unwrap();
    let host_policy = ivm::SyscallPolicy::AbiV1RuntimeLifecycle;
    let lifecycle = Compiler::new_with_options(CompilerOptions {
        host_policy,
        ..CompilerOptions::default()
    })
    .compile_source("seiyaku Profile { view fn read() authorize(anyone) -> int { 1 } }")
    .expect("compile lifecycle contract");
    ivm::verify_contract_artifact_for_policy(&lifecycle, host_policy)
        .expect("valid lifecycle contract");

    // The carrier host accepts only a raw program without a contract interface.
    let profile = ivm::IvmProfileId::C10_GENERIC_CARRIER;
    let mut carrier = ivm::ProgramMetadata::default().encode_for_profile(profile);
    carrier.extend_from_slice(&ivm_abi::encoding::wide::encode_halt().to_le_bytes());
    ivm::IVM::new(100_000)
        .load_program_for_profile(&carrier, profile)
        .expect("valid raw carrier");

    for (artifact, entrypoint) in [(&lifecycle, "read"), (&carrier, "main")] {
        assert!(contract_probe_genesis_registration(artifact, &encoding).is_err());
        assert!(contract_probe_call_intent(artifact, &address, &alias, entrypoint).is_err());
    }
}

#[test]
fn contract_v1_four_validator_probe_compiles_final_syntax() {
    let artifact = contract_state_probe_artifact();
    let parsed = ivm::ProgramMetadata::parse(&artifact).expect("parse V1 network probe");
    assert_eq!(parsed.profile, ivm::IvmProfileId::C10_ABI_V1);
    assert_eq!(parsed.metadata.mode, 0);
    assert_eq!(parsed.metadata.max_cycles, 0);
    let interface = parsed.contract_interface.expect("signed V1 interface");
    assert!(interface.states.iter().any(|state| state.name == "Entries"));
    assert!(
        interface
            .error_types
            .iter()
            .any(|ty| ty.identity == "kotodama::ListError")
    );
    let address = ContractAddress::derive(
        &NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"contract-probe-test-network",
        ))),
        &iroha_test_samples::ALICE_ID,
        0,
        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
    )
    .expect("derive probe address");
    let alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "contract_state_probe",
        None,
        "universal",
    )
    .expect("probe alias");
    for entrypoint in ["hajimari", "verify"] {
        let intent = contract_probe_call_intent(&artifact, &address, &alias, entrypoint)
            .expect("bind exact zero-argument probe call");
        assert_eq!(intent.invocation.contract_address, address);
        assert_eq!(intent.invocation.entrypoint, entrypoint);
        assert!(intent.invocation.arguments.is_none());
        assert_eq!(intent.metadata.iter().count(), 4);
        assert_eq!(
            intent
                .metadata
                .get(&Name::from_str("contract_alias").unwrap()),
            Some(&iroha_primitives::json::Json::new(alias.to_string())),
        );
        assert!(
            intent
                .metadata
                .get(&Name::from_str("contract_payload").unwrap())
                .is_none()
        );
    }
    assert!(contract_probe_call_intent(&artifact, &address, &alias, "missing").is_err());
    let hash = "ab".repeat(32);
    for entrypoint in ["hajimari", "verify"] {
        assert_eq!(
            contract_probe_call_observation(entrypoint, &hash, 123).unwrap(),
            format!("KOTODAMA_CONTRACT_CALL stage={entrypoint} hash={hash} unix_time_ms=123"),
        );
    }
    assert!(contract_probe_call_observation("other", &hash, 123).is_err());
    assert!(contract_probe_call_observation("verify", "abcd", 123).is_err());
    assert!(contract_probe_call_observation("verify", &"AB".repeat(32), 123).is_err());
    assert!(contract_probe_call_observation("verify", &hash, 0).is_err());
}
fn dynamic_access_counter_artifact() -> Vec<u8> {
    let src = r#"
seiyaku DynamicAccessCounter { import permission "CanEnactGovernance" as CanEnactGovernance;
  state StateMap<int, int> Counters;

  fn bump_hidden(int key, int delta) {
    let current = Counters.get(key).unwrap_or(0);
    Counters[key] = current + delta;
  }

  kotoage fn bump_direct(int key, int delta) authorize(CanEnactGovernance) {
    let current = Counters.get(key).unwrap_or(0);
    Counters[key] = current + delta;
  }

  kotoage fn bump_via_helper(int key, int delta) authorize(CanEnactGovernance) {
    bump_hidden(key: key, delta: delta);
  }
}
"#;
    let artifact = kotodama_lang::compiler::Compiler::new()
        .compile_source(src)
        .expect("compile dynamic-access counter program");
    let parsed = ivm::ProgramMetadata::parse(&artifact).expect("parse dynamic-access metadata");
    let interface = parsed
        .contract_interface
        .expect("dynamic-access contract interface");
    for entrypoint_name in ["bump_direct", "bump_via_helper"] {
        let entrypoint = interface
            .entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == entrypoint_name)
            .unwrap_or_else(|| panic!("missing `{entrypoint_name}` entrypoint"));
        assert!(
            entrypoint.write_keys.iter().any(|key| key == "state:*"),
            "`{entrypoint_name}` must transitively report the dynamic StateMap write: {entrypoint:?}"
        );
        assert_eq!(entrypoint.access_hints_complete, Some(false));
        assert!(
            entrypoint
                .access_hints_skipped
                .iter()
                .any(|reason| reason == "dynamic state path is not compiler-resolved")
        );
    }
    artifact
}
// Dynamic int arguments narrow to signed offset/unsigned limit before the host
// query. Failed narrowing preserves NumericFaultV1::InexactConversion (ABI 7);
// values inside those scalar ranges reach the host's DecodeError bounds checks.
const INVALID_PAGINATION_BOUNDS: [(&str, &str, &str, &str, &str); 8] = [
    (
        "negative offset",
        "-1",
        "1",
        "DecodeError",
        "instruction decode error",
    ),
    (
        "negative limit",
        "0",
        "-1",
        "NumericFault",
        "numeric operation failed with ABI fault 7",
    ),
    (
        "offset-plus-limit overflow",
        "9223372036854775807",
        "1",
        "DecodeError",
        "instruction decode error",
    ),
    (
        "zero limit",
        "0",
        "0",
        "DecodeError",
        "instruction decode error",
    ),
    (
        "limit above the maximum",
        "0",
        "65",
        "DecodeError",
        "instruction decode error",
    ),
    (
        "offset above the signed host range",
        "9223372036854775808",
        "1",
        "NumericFault",
        "numeric operation failed with ABI fault 7",
    ),
    (
        "offset above the unsigned host range",
        "18446744073709551616",
        "1",
        "NumericFault",
        "numeric operation failed with ABI fault 7",
    ),
    (
        "limit above the unsigned host range",
        "0",
        "18446744073709551616",
        "NumericFault",
        "numeric operation failed with ABI fault 7",
    ),
];
fn typed_core_query_pager_artifact() -> Vec<u8> {
    let source = r"
seiyaku TypedCoreQueryPager {
  view fn accounts(int offset, int limit) authorize(anyone) -> QueryPage<AccountView> {
    ledger::query::accounts(offset: offset, limit: limit)
  }

  view fn assets(int offset, int limit) authorize(anyone) -> QueryPage<AssetView> {
    ledger::query::assets(offset: offset, limit: limit)
  }

  view fn asset_definitions(int offset, int limit) authorize(anyone) -> QueryPage<AssetDefinitionView> {
    ledger::query::asset_definitions(offset: offset, limit: limit)
  }

  view fn domains(int offset, int limit) authorize(anyone) -> QueryPage<DomainView> {
    ledger::query::domains(offset: offset, limit: limit)
  }

  view fn nfts(int offset, int limit) authorize(anyone) -> QueryPage<NftView> {
    ledger::query::nfts(offset: offset, limit: limit)
  }
}
";
    kotodama_lang::compiler::Compiler::new()
        .compile_source(source)
        .expect("compile typed core-query pager program")
}
fn typed_core_query_page_payload_literals(offset: &str, limit: &str) -> norito::json::Value {
    norito::json::object([
        ("offset", norito::json::Value::from(offset.to_owned())),
        ("limit", norito::json::Value::from(limit.to_owned())),
    ])
    .expect("serialize typed core-query page arguments")
}
fn typed_core_query_page_payload(offset: i64, limit: i64) -> norito::json::Value {
    typed_core_query_page_payload_literals(&offset.to_string(), &limit.to_string())
}
#[test]
fn typed_core_query_pager_preserves_numeric_narrowing_faults() {
    use std::collections::BTreeMap;

    use ivm::{IVM, error::VmTrapKind, numeric::NumericFaultV1};
    use ivm_abi::pointer_abi::{PointerType, encode_tlv};

    let artifact = typed_core_query_pager_artifact();
    let parsed = ivm::ProgramMetadata::parse(&artifact).unwrap();
    let interface = parsed.contract_interface.as_ref().unwrap();
    let run = |entrypoint_name: &str, offset: &str, limit: &str| {
        let entrypoint = interface
            .entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == entrypoint_name)
            .unwrap();
        let payload = iroha_primitives::json::Json::try_new(
            typed_core_query_page_payload_literals(offset, limit),
        )
        .unwrap();
        let record = ivm_abi::arguments::encode_argument_record_from_json(
            entrypoint.argument_schema.as_ref().unwrap(),
            &payload,
        )
        .unwrap();
        let key: Name = ivm_abi::arguments::ENTRYPOINT_ARGUMENT_RECORD_PUBLIC_INPUT_KEY
            .parse()
            .unwrap();
        let host = ivm::host::DefaultHost::new().with_public_inputs(BTreeMap::from([(
            key,
            encode_tlv(PointerType::NoritoBytes, &record).unwrap(),
        )]));
        let mut vm = IVM::new(1_000_000);
        vm.load_program(&artifact).unwrap();
        vm.select_entrypoint(entrypoint_name).unwrap();
        vm.set_host(host);
        let error = vm
            .run()
            .expect_err("this host has no committed query state");
        assert!(
            vm.public_call_result_word(0).is_err(),
            "a failed pager must not publish a page"
        );
        let trap = vm
            .last_diagnostic()
            .expect("capture semantic fault")
            .trap_kind;
        (error, trap)
    };
    let narrowing_cases = [
        "negative limit",
        "offset above the signed host range",
        "offset above the unsigned host range",
        "limit above the unsigned host range",
    ];
    for entrypoint in ["accounts", "assets", "asset_definitions", "domains", "nfts"] {
        // This is an execution control, not a successful ledger query: valid
        // scalar arguments reach the real query syscall, which DefaultHost
        // deliberately cannot serve. Invalid narrowing must fail before it.
        let (error, trap) = run(entrypoint, "0", "1");
        assert!(matches!(
            error.as_unmetered(),
            VmErrorRef::Trap(VmTrap::NotImplemented { syscall })
                if *syscall == ivm::syscalls::SYSCALL_CORE_QUERY_PAGE
        ));
        assert_eq!(trap, VmTrapKind::NotImplemented);
        for label in narrowing_cases {
            let (_, offset, limit, expected_trap, expected_message) = INVALID_PAGINATION_BOUNDS
                .iter()
                .find(|case| case.0 == label)
                .unwrap();
            let (error, trap) = run(entrypoint, offset, limit);
            assert!(
                matches!(
                    error.as_unmetered(),
                    VmErrorRef::Trap(VmTrap::NumericFault(NumericFaultV1::InexactConversion))
                ),
                "{entrypoint}: {label}: {error}"
            );
            assert_eq!(trap, VmTrapKind::NumericFault, "{entrypoint}: {label}");
            assert_eq!(format!("{trap:?}"), *expected_trap, "{entrypoint}: {label}");
            assert_eq!(
                error.as_unmetered().to_string(),
                *expected_message,
                "{entrypoint}: {label}"
            );
        }
    }
}

fn typed_core_query_bounds_batch_request(
    authority: &AccountId,
    contract_address: &ContractAddress,
    entrypoint: &str,
) -> Result<norito::json::Value> {
    let items = INVALID_PAGINATION_BOUNDS
        .iter()
        .map(|(label, offset, limit, _, _)| {
            norito::json::object([
                ("request_id", norito::json::Value::from((*label).to_owned())),
                (
                    "contract_address",
                    norito::json::to_value(contract_address)?,
                ),
                (
                    "entrypoint",
                    norito::json::Value::from(entrypoint.to_owned()),
                ),
                (
                    "payload",
                    typed_core_query_page_payload_literals(offset, limit),
                ),
                ("gas_limit", norito::json::Value::from(1_000_000_u64)),
            ])
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(norito::json::object([
        ("authority", norito::json::to_value(authority)?),
        ("gas_limit", norito::json::Value::from(1_000_000_u64)),
        ("items", norito::json::Value::Array(items)),
    ])?)
}

#[test]
fn typed_core_query_bounds_batch_preserves_all_single_view_inputs() {
    let authority = &*iroha_test_samples::ALICE_ID;
    let address = ContractAddress::derive(
        &NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"typed-query-batch-fixture",
        ))),
        authority,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let request = typed_core_query_bounds_batch_request(authority, &address, "accounts").unwrap();
    let fields = request.as_object().unwrap();
    assert_eq!(fields.len(), 3);
    assert_eq!(
        fields.get("authority"),
        Some(&norito::json::to_value(authority).unwrap())
    );
    assert_eq!(
        fields
            .get("gas_limit")
            .and_then(norito::json::Value::as_u64),
        Some(1_000_000)
    );
    let items = fields.get("items").unwrap().as_array().unwrap();
    assert_eq!(items.len(), 8);
    for (item, (label, offset, limit, _, _)) in items.iter().zip(INVALID_PAGINATION_BOUNDS) {
        let mut item = item.as_object().unwrap().clone();
        assert_eq!(item.remove("request_id").unwrap().as_str(), Some(label));
        item.insert("authority".to_owned(), fields["authority"].clone());
        // The batch execution owner constructs this same single-view DTO per
        // item. Decode through that public type to check its complete inputs.
        let item: iroha_torii::ContractViewDto =
            norito::json::from_value(norito::json::Value::Object(item)).unwrap();
        assert_eq!(&item.authority, authority);
        assert_eq!(item.contract_address.as_ref(), Some(&address));
        assert!(item.contract_alias.is_none());
        assert_eq!(item.entrypoint, "accounts");
        assert_eq!(item.gas_limit, 1_000_000);
        assert_eq!(
            item.payload
                .as_ref()
                .unwrap()
                .try_into_any_norito::<norito::json::Value>()
                .unwrap(),
            typed_core_query_page_payload_literals(offset, limit)
        );
    }
}
async fn post_typed_core_query_page(
    http: &reqwest::Client,
    client: &iroha::blocking::Client,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
    payload: norito::json::Value,
) -> Result<(StatusCode, norito::json::Value)> {
    let bound_client = client.client();
    let request = norito::json::object([
        (
            "authority",
            norito::json::Value::from(bound_client.account().to_string()),
        ),
        (
            "contract_address",
            norito::json::to_value(contract_address)?,
        ),
        (
            "entrypoint",
            norito::json::Value::from(entrypoint.to_owned()),
        ),
        ("payload", payload),
        ("gas_limit", norito::json::Value::from(1_000_000_u64)),
    ])?;
    post_signed_contract_request(http, client, "v1/contracts/view", request).await
}
async fn post_signed_contract_request(
    http: &reqwest::Client,
    client: &iroha::blocking::Client,
    path: &str,
    request: norito::json::Value,
) -> Result<(StatusCode, norito::json::Value)> {
    // Retain raw status/error access for semantic-negative assertions.
    let response = signed_contract_post(http, client.client(), path, &request, "typed-query-view")?
        .send()
        .await?;
    let status = response.status();
    let body = response.bytes().await?;
    let body = norito::json::from_slice(&body)
        .map_err(|error| eyre!("{path} returned {status} with invalid JSON: {error}"))?;
    Ok((status, body))
}
async fn invoke_typed_core_query_page(
    client: iroha::blocking::Client,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
    offset: i64,
    limit: i64,
) -> Result<norito::json::Value> {
    let contract_address = contract_address.clone();
    let entrypoint = entrypoint.to_owned();
    let payload = typed_core_query_page_payload(offset, limit);
    let response = read_on_dedicated_thread(move || {
        client.client().post_contract_view_json(
            &iroha_test_samples::ALICE_ID,
            Some(&contract_address),
            None,
            &entrypoint,
            Some(&payload),
            1_000_000,
        )
    })
    .await?;
    response
        .get("result")
        .cloned()
        .ok_or_else(|| eyre!("contract view response is missing result: {response:?}"))
}
fn typed_query_page_parts(
    result: &norito::json::Value,
    view_name: &str,
) -> Result<(Vec<String>, Option<i64>)> {
    let result = result
        .as_object()
        .ok_or_else(|| eyre!("typed {view_name} page is not an object: {result:?}"))?;
    if result.len() != 2 || !result.contains_key("items") || !result.contains_key("next_offset") {
        return Err(eyre!(
            "typed {view_name} page must contain exactly items and next_offset: {result:?}"
        ));
    }
    let items = result
        .get("items")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre!("typed {view_name} page is missing its items list: {result:?}"))?;
    let ids = items
        .iter()
        .map(|item| {
            item.get("id")
                .and_then(norito::json::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| eyre!("typed {view_name} is missing its id: {item:?}"))
        })
        .collect::<Result<Vec<_>>>()?;
    if ids.len() > ivm::core_query::QUERY_PAGE_CAPACITY_V1 {
        return Err(eyre!(
            "typed {view_name} page contains {} items; maximum is {}",
            ids.len(),
            ivm::core_query::QUERY_PAGE_CAPACITY_V1,
        ));
    }
    let next_offset = result
        .get("next_offset")
        .and_then(norito::json::Value::as_object)
        .ok_or_else(|| eyre!("typed {view_name} page is missing next_offset: {result:?}"))?;
    if next_offset.len() != 1 {
        return Err(eyre!(
            "typed {view_name} page contains a non-canonical next_offset: {result:?}"
        ));
    }
    let next_offset = if let Some(offset) = next_offset.get("some") {
        let raw = offset.as_str().ok_or_else(|| {
            eyre!("typed {view_name} page contains a non-canonical next_offset Int: {result:?}")
        })?;
        let parsed = raw.parse::<i64>().map_err(|error| {
            eyre!(
                "typed {view_name} page contains an out-of-range next_offset Int: \
                 {result:?}: {error}"
            )
        })?;
        if parsed.to_string() != raw {
            return Err(eyre!(
                "typed {view_name} page contains a non-canonical next_offset Int: {result:?}"
            ));
        }
        if parsed < 0 {
            return Err(eyre!(
                "typed {view_name} page contains a negative next_offset: {result:?}"
            ));
        }
        if ids.is_empty() {
            return Err(eyre!(
                "typed {view_name} page contains next_offset without making progress: {result:?}"
            ));
        }
        let next_offset_usize = usize::try_from(parsed).map_err(|_| {
            eyre!("typed {view_name} page contains an out-of-range next_offset: {result:?}")
        })?;
        if next_offset_usize < ids.len() {
            return Err(eyre!(
                "typed {view_name} page contains next_offset before its returned item count: \
                 {result:?}"
            ));
        }
        Some(parsed)
    } else if next_offset
        .get("none")
        .and_then(norito::json::Value::as_bool)
        == Some(true)
    {
        None
    } else {
        return Err(eyre!(
            "typed {view_name} page contains a non-canonical next_offset: {result:?}"
        ));
    };
    Ok((ids, next_offset))
}
#[test]
fn typed_query_page_parts_require_canonical_active_only_option_int() {
    for (source, expected) in [
        (
            r#"{"items":[{"id":"item"}],"next_offset":{"some":"3"}}"#,
            Some(3),
        ),
        (r#"{"items":[],"next_offset":{"none":true}}"#, None),
    ] {
        let page = norito::json::from_str(source).expect("parse canonical typed query page");
        assert_eq!(
            typed_query_page_parts(&page, "TestView")
                .expect("accept canonical active-only Option<Int>")
                .1,
            expected
        );
    }
    for source in [
        r#"{"items":[],"next_offset":{"some":3}}"#,
        r#"{"items":[],"next_offset":{"some":"03"}}"#,
        r#"{"items":[],"next_offset":{"some":"+3"}}"#,
        r#"{"items":[],"next_offset":{"some":"-0"}}"#,
        r#"{"items":[],"next_offset":{"some":"9223372036854775808"}}"#,
        r#"{"items":[],"next_offset":{"none":false}}"#,
        r#"{"items":[],"next_offset":{"some":"3","none":true}}"#,
        r#"{"items":[],"next_offset":{"unknown":true}}"#,
        r#"{"items":[],"next_offset":{"none":true},"cursor":null}"#,
        r#"{"items":[{"id":"item"}],"next_offset":{"some":"-3"}}"#,
        r#"{"items":[],"next_offset":{"some":"3"}}"#,
        r#"{"items":[{"id":"a"},{"id":"b"}],"next_offset":{"some":"1"}}"#,
    ] {
        let page = norito::json::from_str(source).expect("parse malformed typed query page");
        assert!(
            typed_query_page_parts(&page, "TestView").is_err(),
            "accepted non-canonical active-only Option<Int>: {source}"
        );
    }
    let oversized_items = (0..=ivm::core_query::QUERY_PAGE_CAPACITY_V1)
        .map(|index| format!(r#"{{"id":"item{index}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let oversized = norito::json::from_str(&format!(
        r#"{{"items":[{oversized_items}],"next_offset":{{"none":true}}}}"#
    ))
    .expect("parse oversized typed query page");
    assert!(
        typed_query_page_parts(&oversized, "TestView").is_err(),
        "accepted a typed query page above the V1 capacity"
    );
}
fn assert_typed_query_projection(
    result: &norito::json::Value,
    view_name: &str,
    expected_fields: &[&str],
) -> Result<()> {
    let items = result
        .get("items")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre!("typed {view_name} page is missing its items list: {result:?}"))?;
    for item in items {
        let object = item
            .as_object()
            .ok_or_else(|| eyre!("typed {view_name} is not an object: {item:?}"))?;
        if object.len() != expected_fields.len()
            || !expected_fields
                .iter()
                .all(|field| object.contains_key(*field))
        {
            return Err(eyre!(
                "{view_name} must return only fields {expected_fields:?}: {item:?}"
            ));
        }
    }
    Ok(())
}
fn assert_canonical_query_order<T>(ids: &[T], entity_name: &str)
where
    T: Clone + Ord + std::fmt::Debug,
{
    let mut sorted = ids.to_vec();
    sorted.sort();
    assert_eq!(
        ids,
        sorted.as_slice(),
        "the ledger {entity_name} query must expose canonical ID order"
    );
}

async fn bounded_core_collection_ids<T>(
    account: &iroha::client::AccountClient,
    collection: Collection,
) -> Result<Vec<T>>
where
    T: norito::json::JsonDeserialize + Ord,
{
    let mut query = ListQuery::new().limit(3);
    let mut cursors = std::collections::BTreeSet::new();
    let mut ids = Vec::new();
    // The fixture contains at most 64 visible entities per family. Retain a
    // finite scan bound while following even empty pages with a continuation.
    for _ in 0..64 {
        let page = account.list_page(&collection, &query).await?;
        eyre::ensure!(
            page.items.len() <= 3,
            "{} page exceeded its limit",
            collection.name()
        );
        for row in &page.items {
            let id: T = norito::json::from_value(
                row.get("id")
                    .ok_or_else(|| eyre!("{} row is missing its ID", collection.name()))?
                    .clone(),
            )?;
            eyre::ensure!(
                ids.last().is_none_or(|previous| previous < &id),
                "{} collection IDs must advance in canonical order without duplicates",
                collection.name(),
            );
            ids.push(id);
            eyre::ensure!(
                ids.len() <= 64,
                "{} fixture exceeds 64 entities",
                collection.name()
            );
        }
        let Some(next) = query.next_page(&page) else {
            return Ok(ids);
        };
        eyre::ensure!(
            cursors.insert(page.next_cursor.expect("continuation has a cursor")),
            "{} collection cursor repeated",
            collection.name(),
        );
        query = next;
    }
    Err(eyre!("{} collection exceeded 64 pages", collection.name()))
}

fn signed_consensus_handshake(
    network: &sandbox::SerializedNetwork,
) -> Result<ConsensusHandshakeMetadata> {
    let mut handshakes = network
        .genesis_isi()
        .iter()
        .flatten()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<SetParameter>())
        .filter_map(|set_parameter| match set_parameter.inner() {
            Parameter::Custom(custom)
                if custom.id() == &consensus_metadata::handshake_meta_id() =>
            {
                Some(custom)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if handshakes.len() != 1 {
        return Err(eyre!(
            "genesis must contain exactly one signed consensus handshake; found {}",
            handshakes.len()
        ));
    }
    let custom = handshakes
        .pop()
        .expect("length checked before reading consensus handshake");
    norito::json::from_str(custom.payload().get())
        .map_err(|error| eyre!("decode signed consensus handshake metadata: {error}"))
}
/// Authenticate the original contiguous native chain on every peer and, when
/// selected, join the exact successful transaction to its certified execution.
pub(super) async fn verify_contract_finality_everywhere(
    network: &sandbox::SerializedNetwork,
    height: u64,
    transaction_hash: Option<Hash>,
) -> Result<()> {
    verify_contract_outcome_everywhere(
        network,
        height,
        transaction_hash.map(|hash| (hash, ExpectedCall::Applied)),
    )
    .await
    .map(|_| ())
}

/// Expected application disposition of an exact signed invocation.
#[derive(Clone, Copy, Debug)]
pub(super) enum ExpectedCall {
    Applied,
    Rejected {
        contract: &'static str,
        variant: &'static str,
        code: u32,
    },
}

impl ExpectedCall {
    fn matches(
        self,
        result: iroha_data_model::block::execution_output::TransactionResultRef<'_>,
    ) -> bool {
        use iroha_data_model::{
            ValidationFail,
            block::execution_output::TransactionRejectionRef,
            ivm_c10::{TransactionRejectionReasonC10V1, ValidationFailC10V1},
            transaction::error::TransactionRejectionReason,
        };
        match (self, result.as_ref()) {
            (Self::Applied, Ok(_)) => true,
            (
                Self::Rejected {
                    contract,
                    variant,
                    code,
                },
                Err(reason),
            ) => {
                let rejection = match reason {
                    TransactionRejectionRef::Baseline(TransactionRejectionReason::Validation(
                        ValidationFail::ContractRejected(rejection),
                    ))
                    | TransactionRejectionRef::C10(TransactionRejectionReasonC10V1::Validation(
                        ValidationFailC10V1::ContractRejected(rejection),
                    )) => rejection,
                    _ => return false,
                };
                rejection.contract.as_ref() == contract
                    && rejection.name == variant
                    && rejection.code == code
            }
            _ => false,
        }
    }
}

/// Verify the exact transaction and outcome against each validator's certified tip.
/// A receipt alone cannot authenticate a successful execution or a charged rejection.
pub(super) async fn verify_contract_outcome_everywhere(
    network: &sandbox::SerializedNetwork,
    height: u64,
    transaction: Option<(Hash, ExpectedCall)>,
) -> Result<Option<iroha_data_model::block::consensus::NexusFeeReceipt>> {
    use iroha_data_model::sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier};
    let genesis = network.genesis().0;
    let validators = iroha_genesis::signed_genesis_validator_pops(&genesis)?
        .into_iter()
        .map(|(public_key, proof_of_possession)| FinalityValidator {
            public_key,
            proof_of_possession,
        })
        .collect();
    let selected =
        SumeragiFinalityVerifier::new(&genesis, network.chain_id().as_ref(), validators)?;
    let deadline = Instant::now() + network.sync_timeout();
    let mut common = None;
    for peer in network.peers() {
        wait_for_contract_applied_height(peer, height, network.sync_timeout()).await?;
        let context = read_on_dedicated_thread({
            let client = peer
                .client()
                .client()
                .clone()
                .with_request_deadline(deadline);
            let mut verifier = selected.clone();
            move || -> Result<_> {
                let mut tip = None;
                for current in 1..=height {
                    let proof = client.get_sumeragi_finality_proof(
                        NonZeroU64::new(current).unwrap(),
                        verifier.root_scope(),
                    )?;
                    tip = Some(verifier.verify(&proof)?);
                }
                let tip = tip.ok_or_else(|| eyre!("finality height must be positive"))?;
                let mut receipt = None;
                if let Some((hash, expected)) = transaction {
                    let details =
                        client.get_transaction_details(HashOf::from_untyped_unchecked(hash))?;
                    let committed = &details.transaction;
                    tip.verify_transaction_execution(client.network_id(), committed)?;
                    eyre::ensure!(
                        Hash::from(*committed.entrypoint_hash()) == hash
                            && expected.matches(committed.result()),
                        "expected {expected:?} for {hash}, got {:?}",
                        committed.result().as_ref().err()
                    );
                    if let Some(fee) = committed.result().nexus_fee_receipt() {
                        fee.validate_for_network_input(committed.entrypoint(), height)
                            .map_err(|error| {
                                eyre!("invalid payment evidence for {hash}: {error}")
                            })?;
                        receipt = Some(fee.clone());
                    }
                }
                Ok((tip.context_id(), receipt))
            }
        })
        .await?;
        if let Some(expected) = &common {
            eyre::ensure!(
                &context == expected,
                "validators disagree on the certified execution context or fee receipt"
            );
        }
        common = Some(context);
    }
    common
        .map(|(_, receipt)| receipt)
        .ok_or_else(|| eyre!("no validator certified the contract execution"))
}

fn dynamic_counter_args(key: i64, delta: i64) -> norito::json::Value {
    norito::json::object([
        ("key", norito::json::Value::from(key.to_string())),
        ("delta", norito::json::Value::from(delta.to_string())),
    ])
    .expect("serialize dynamic counter arguments")
}
fn dynamic_counter_call_intent(
    artifact: &[u8],
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
    payload: &norito::json::Value,
) -> iroha::client::ContractCallDraftIntent {
    use iroha_data_model::transaction::executable::{ContractArgumentRecord, ContractInvocation};

    let verified =
        ivm::verify_contract_artifact(artifact).expect("verify dynamic counter artifact");
    let schema = verified
        .contract_interface
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == entrypoint)
        .and_then(|descriptor| descriptor.argument_schema.as_ref())
        .unwrap_or_else(|| panic!("missing argument schema for `{entrypoint}`"));
    let argument_bytes = ivm_abi::arguments::encode_argument_record_from_json(
        schema,
        &iroha_primitives::json::Json::from(payload.clone()),
    )
    .expect("encode dynamic counter argument record");
    let arguments = ContractArgumentRecord::try_new(argument_bytes)
        .expect("bound dynamic counter argument record");

    let mut metadata = Metadata::default();
    for (key, value) in [
        (
            "contract_address",
            iroha_primitives::json::Json::new(contract_address.to_string()),
        ),
        (
            "contract_code_hash",
            iroha_primitives::json::Json::new(verified.code_hash.to_string()),
        ),
        (
            "contract_entrypoint",
            iroha_primitives::json::Json::new(entrypoint.to_owned()),
        ),
        (
            "contract_payload",
            iroha_primitives::json::Json::from(payload.clone()),
        ),
    ] {
        metadata.insert(
            Name::from_str(key).expect("static contract metadata key"),
            value,
        );
    }
    iroha::client::ContractCallDraftIntent {
        invocation: ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: verified.code_hash,
            entrypoint: entrypoint.to_owned(),
            arguments: Some(arguments),
        },
        metadata,
    }
}

#[test]
fn dynamic_counter_intent_binds_address_without_alias_metadata() {
    let artifact = dynamic_access_counter_artifact();
    let verified = ivm::verify_contract_artifact(&artifact).expect("verify counter artifact");
    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"dynamic-counter-intent-network",
    )));
    let address = ContractAddress::derive(
        &network_id,
        &iroha_test_samples::ALICE_ID,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive counter address");
    for (entrypoint, key, delta) in [
        ("bump_direct", 7, 3),
        ("bump_via_helper", 7, 5),
        ("bump_direct", 8, 11),
        ("bump_via_helper", 9, 13),
    ] {
        let payload = dynamic_counter_args(key, delta);
        assert_eq!(payload["key"], norito::json::Value::from(key.to_string()));
        assert_eq!(
            payload["delta"],
            norito::json::Value::from(delta.to_string())
        );
        let intent = dynamic_counter_call_intent(&artifact, &address, entrypoint, &payload);
        assert_eq!(intent.invocation.contract_address, address);
        assert_eq!(intent.invocation.expected_code_hash, verified.code_hash);
        assert_eq!(intent.invocation.entrypoint, entrypoint);
        assert!(intent.invocation.arguments.is_some());
        assert_eq!(intent.metadata.iter().count(), 4);
        assert!(
            intent
                .metadata
                .get(&Name::from_str("contract_alias").unwrap())
                .is_none()
        );
        for (key, expected) in [
            (
                "contract_address",
                iroha_primitives::json::Json::new(address.to_string()),
            ),
            (
                "contract_code_hash",
                iroha_primitives::json::Json::new(verified.code_hash.to_string()),
            ),
            (
                "contract_entrypoint",
                iroha_primitives::json::Json::new(entrypoint),
            ),
            (
                "contract_payload",
                iroha_primitives::json::Json::from(payload),
            ),
        ] {
            assert_eq!(
                intent.metadata.get(&Name::from_str(key).unwrap()),
                Some(&expected)
            );
        }
    }
}
// Every caller reads the selected peer's State. A global fanout, cache or
// another transaction's height cannot establish that peer's application.
pub(super) async fn wait_for_tx_applied(
    client: &iroha::client::Client,
    hash: HashOf<SignedTransaction>,
    timeout: Duration,
    stage: &str,
) -> Result<u64> {
    use eyre::WrapErr as _;

    client
        .wait_until_transaction_applied_local(
            hash,
            iroha::client::TransactionWaitOptions {
                timeout,
                poll_interval: Duration::from_millis(250),
            },
        )
        .await
        .wrap_err_with(|| format!("{stage}: observing local application of {hash}"))?
        .block_height
        .filter(|height| *height > 0)
        .ok_or_else(|| eyre!("{stage}: locally applied transaction {hash} has no valid height"))
}

#[tokio::test]
async fn contract_application_follows_only_the_original_peer_and_hash() -> Result<()> {
    use iroha::http::{HttpTransport, Method, Response, TransportFuture, TransportRequest};
    use iroha_torii_shared::{
        ErrorDetails, ErrorEnvelope, PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE,
        PipelineTransactionStatusNotFoundV1,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct Observer {
        hash: HashOf<SignedTransaction>,
        reads: Mutex<std::collections::VecDeque<(u16, Vec<u8>)>>,
    }

    impl HttpTransport for Observer {
        fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
            panic!("contract observation must use the asynchronous transport")
        }

        fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
            Box::pin(async move {
                assert_eq!(request.method, Method::GET);
                assert_eq!(request.url.path(), "/v1/pipeline/transactions/status");
                assert!(request.body.is_empty());
                assert!(request.timeout.is_some());
                let query = request.url.query_pairs().collect::<Vec<_>>();
                assert_eq!(query.len(), 2);
                let hash = self.hash.to_string();
                assert!(query.iter().any(|(k, v)| k == "hash" && v == &hash));
                assert!(query.iter().any(|(k, v)| k == "scope" && v == "local"));
                let (code, body) = self
                    .reads
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected read");
                Ok(Response::builder()
                    .status(code)
                    .header("content-type", "application/json")
                    .body(body)?)
            })
        }
    }

    let hash = HashOf::from_untyped_unchecked(Hash::new(b"contract observer"));
    let absence = ErrorEnvelope::new(
        PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE,
        "Missing status.",
    )
    .with_details(ErrorDetails {
        pipeline_transaction_status_not_found: Some(PipelineTransactionStatusNotFoundV1::new(
            &hash, "local",
        )),
        ..ErrorDetails::default()
    });
    let status = |source: &str, status: norito::json::Value| {
        norito::json::to_vec(&norito::json!({
            "hash": (hash.to_string()),
            "scope": "local",
            "resolved_from": source,
            "status": status
        }))
    };
    let at_height = |kind: &str, source: &str, height: u64| {
        status(
            source,
            norito::json!({"kind": kind, "block_height": height}),
        )
    };
    let observer = Arc::new(Observer {
        hash,
        reads: Mutex::new(
            [
                (200, at_height("Queued", "cache", 1)?),
                (404, norito::json::to_vec(&absence)?),
                (200, at_height("Applied", "cache", 7)?),
                (200, at_height("Applied", "state", 8)?),
                (200, at_height("Applied", "state", 0)?),
                (200, status("state", norito::json!({"kind": "Applied"}))?),
            ]
            .into(),
        ),
    });
    let client = iroha::client::Client::builder(contract_http_fixture()?)
        .http_transport(observer.clone())
        .build()?;
    let budget = Duration::from_secs(10);
    assert_eq!(
        wait_for_tx_applied(&client, hash, budget, "hajimari").await?,
        8
    );
    for case in ["zero", "missing"] {
        let error = wait_for_tx_applied(&client, hash, budget, "verify")
            .await
            .expect_err("local application requires a positive height");
        assert_eq!(
            error.to_string(),
            format!("verify: observing local application of {hash}")
        );
        assert!(
            matches!(
                error.downcast_ref::<iroha::Error>(),
                Some(iroha::Error::ResponseBinding {
                    operation: "pipeline.transaction_status",
                    field: "status.block_height",
                })
            ),
            "{case} height: {error:#}"
        );
    }
    assert!(observer.reads.lock().unwrap().is_empty());
    Ok(())
}

async fn deploy_contract_artifact(
    client: &iroha::blocking::Client,
    artifact: &[u8],
    alias_name: &str,
    stage: &str,
) -> Result<(iroha_data_model::smart_contract::ContractAddress, Hash, u64)> {
    let contract_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        alias_name,
        None,
        "universal",
    )
    .map_err(|error| eyre!("{stage}: invalid contract alias: {error}"))?;
    let (contract_address, _, _, deployment_tx_hash) = read_on_dedicated_thread({
        let client = client.clone();
        let artifact = artifact.to_vec();
        move || deploy_contract_locally_signed(&client, &artifact, contract_alias)
    })
    .await?;
    let deployment_block_height = wait_for_tx_applied(
        client.client(),
        deployment_tx_hash,
        Duration::from_secs(60),
        stage,
    )
    .await?;
    Ok((
        contract_address,
        Hash::from(deployment_tx_hash),
        deployment_block_height,
    ))
}
pub(super) async fn contract_state_json_value(
    http: &reqwest::Client,
    torii_url: &reqwest::Url,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    path: &str,
) -> Result<norito::json::Value> {
    let mut url = torii_url.join("v1/contracts/state")?;
    url.query_pairs_mut()
        .append_pair("contract_address", contract_address.as_ref())
        .append_pair("path", path)
        .append_pair("decode", "json");
    let response = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(eyre!("contract state `{path}` returned {status}: {body}"));
    }
    let payload: norito::json::Value = norito::json::from_str(&body)?;
    exact_contract_state_value(&payload, contract_address.as_ref(), path)
}

fn exact_contract_state_value(
    payload: &norito::json::Value,
    address: &str,
    path: &str,
) -> Result<norito::json::Value> {
    if payload
        .get("contract_address")
        .and_then(norito::json::Value::as_str)
        != Some(address)
        || payload.get("path").and_then(norito::json::Value::as_str) != Some(path)
    {
        return Err(eyre!(
            "contract state response did not match {address} at `{path}`: {payload:?}"
        ));
    }
    let entry = payload
        .get("entries")
        .and_then(norito::json::Value::as_array)
        .and_then(|entries| match entries.as_slice() {
            [entry] if entry.get("path").and_then(norito::json::Value::as_str) == Some(path) => {
                Some(entry)
            }
            _ => None,
        })
        .ok_or_else(|| eyre!("contract state expected a single entry for `{path}`: {payload:?}"))?;
    if entry.get("found").and_then(norito::json::Value::as_bool) != Some(true) {
        return Err(eyre!("contract state `{path}` was not found: {payload:?}"));
    }
    entry
        .get("value_json")
        .cloned()
        .ok_or_else(|| eyre!("contract state `{path}` was not decoded: {payload:?}"))
}

#[test]
fn exact_contract_state_requires_one_matching_row_in_the_requested_contract() {
    let payload = norito::json!({
        "contract_address": "counter",
        "path": "Counters/7",
        "entries": [{"path": "Counters/7", "found": true, "value_json": "8"}]
    });
    let read =
        |body: &norito::json::Value| exact_contract_state_value(body, "counter", "Counters/7");
    assert_eq!(read(&payload).unwrap(), norito::json::Value::from("8"));
    assert!(exact_contract_state_value(&payload, "other", "Counters/7").is_err());
    assert!(exact_contract_state_value(&payload, "counter", "Counters/8").is_err());
    for entries in [
        norito::json!([]),
        norito::json!([{"path": "Counters/8", "found": true, "value_json": "8"}]),
        norito::json!([{"path": "Counters/7", "found": false, "value_json": "8"}]),
        norito::json!([{"path": "Counters/7", "found": true}]),
        norito::json!([
            {"path": "Counters/7", "found": true, "value_json": "8"},
            {"path": "Counters/8", "found": true, "value_json": "8"}
        ]),
    ] {
        let mut wrong = payload.clone();
        wrong
            .as_object_mut()
            .unwrap()
            .insert("entries".into(), entries);
        assert!(
            read(&wrong).is_err(),
            "accepted unexpected response {wrong:?}"
        );
    }
}

async fn contract_view_json_value(
    client: iroha::blocking::Client,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
) -> Result<norito::json::Value> {
    let contract_address = contract_address.clone();
    let entrypoint = entrypoint.to_owned();
    let response = read_on_dedicated_thread(move || {
        client.client().post_contract_view_json(
            &iroha_test_samples::ALICE_ID,
            Some(&contract_address),
            None,
            &entrypoint,
            None,
            CONTRACT_STATE_PROBE_GAS_LIMIT,
        )
    })
    .await?;
    response
        .get("result")
        .cloned()
        .ok_or_else(|| eyre!("contract view response is missing result: {response:?}"))
}

pub(super) async fn wait_for_contract_applied_height(
    peer: &iroha_test_network::NetworkPeer,
    height: u64,
    timeout: Duration,
) -> Result<()> {
    let mut last_observation = "no applied-state status response".to_owned();
    tokio::time::timeout(timeout, async {
        loop {
            match peer.status().await {
                Ok(status) if status.blocks >= height => return,
                Ok(status) => last_observation = format!("applied height {}", status.blocks),
                Err(error) => last_observation = error.to_string(),
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .map_err(|_| eyre!("contract peer did not apply height {height}: {last_observation}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The snapshot mirrors each lifecycle flag of the Torii contract JSON one-to-one."
)]
struct ContractLifecycleSnapshot {
    version: u64,
    active: bool,
    origin: String,
    origin_account: String,
    owner: String,
    pending_owner: Option<String>,
    parliament_delegated: bool,
    active_code_hash_hex: Option<String>,
    revision: u64,
    emergency_hold_present: bool,
    emergency_hold_active: bool,
}

fn optional_json_string(
    value: Option<&norito::json::Value>,
    field: &str,
) -> Result<Option<String>> {
    match value {
        None => Err(eyre!("governed contract response is missing `{field}`")),
        Some(norito::json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|value| Some(value.to_owned()))
            .ok_or_else(|| eyre!("governed contract field `{field}` is not a string or null")),
    }
}

fn contract_lifecycle_snapshot(
    response: &norito::json::Value,
) -> Result<ContractLifecycleSnapshot> {
    if response.get("found").and_then(norito::json::Value::as_bool) != Some(true) {
        return Err(eyre!(
            "governed contract response has no retained lifecycle: {response:?}"
        ));
    }
    let active = response
        .get("active")
        .and_then(norito::json::Value::as_bool)
        .ok_or_else(|| eyre!("governed contract response has no `active` flag: {response:?}"))?;
    let emergency_hold_active = response
        .get("emergency_hold_active")
        .and_then(norito::json::Value::as_bool)
        .ok_or_else(|| eyre!("governed contract response has no hold status: {response:?}"))?;
    let lifecycle = response
        .get("lifecycle")
        .and_then(norito::json::Value::as_object)
        .ok_or_else(|| eyre!("governed contract response has no lifecycle: {response:?}"))?;
    let string_field = |field: &str| -> Result<String> {
        lifecycle
            .get(field)
            .and_then(norito::json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| eyre!("governed contract lifecycle has no `{field}`: {response:?}"))
    };
    let parliament_delegated = lifecycle
        .get("parliament_delegated")
        .and_then(norito::json::Value::as_bool)
        .ok_or_else(|| eyre!("governed contract lifecycle has no delegation flag: {response:?}"))?;
    let revision = lifecycle
        .get("revision")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre!("governed contract lifecycle has no revision: {response:?}"))?;
    let version = lifecycle
        .get("version")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre!("governed contract lifecycle has no version: {response:?}"))?;
    let emergency_hold_present = match lifecycle.get("emergency_hold") {
        None => {
            return Err(eyre!(
                "governed contract lifecycle has no emergency-hold field: {response:?}"
            ));
        }
        Some(norito::json::Value::Null) => false,
        Some(norito::json::Value::Object(_)) => true,
        Some(_) => {
            return Err(eyre!(
                "governed contract lifecycle has malformed emergency-hold state: {response:?}"
            ));
        }
    };
    Ok(ContractLifecycleSnapshot {
        version,
        active,
        origin: string_field("origin")?,
        origin_account: string_field("origin_account")?,
        owner: string_field("owner")?,
        pending_owner: optional_json_string(lifecycle.get("pending_owner"), "pending_owner")?,
        parliament_delegated,
        active_code_hash_hex: optional_json_string(
            lifecycle.get("active_code_hash_hex"),
            "active_code_hash_hex",
        )?,
        revision,
        emergency_hold_present,
        emergency_hold_active,
    })
}

async fn wait_for_contract_lifecycle_on_all_peers(
    network: &iroha_test_network::Network,
    contract_address: &ContractAddress,
    expected: &ContractLifecycleSnapshot,
    stage: &str,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut last_observed = Vec::new();
    loop {
        last_observed.clear();
        let mut converged = true;
        for (peer_index, peer) in network.peers().iter().enumerate() {
            let client = peer.client_for(
                &iroha_test_samples::ALICE_ID,
                iroha_test_samples::ALICE_KEYPAIR.private_key().clone(),
            );
            let contract_address = contract_address.clone();
            let observed = read_on_dedicated_thread(move || {
                client
                    .client()
                    .get_gov_contract_json(&contract_address)
                    .and_then(|response| contract_lifecycle_snapshot(&response))
            })
            .await;
            match observed {
                Ok(snapshot) => {
                    converged &= &snapshot == expected;
                    last_observed.push(format!("peer {peer_index}: {snapshot:?}"));
                }
                Err(error) => {
                    converged = false;
                    last_observed.push(format!("peer {peer_index}: error={error:#}"));
                }
            }
        }
        if converged {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{stage}: four peers did not converge on {expected:?}; last observations: {}",
                last_observed.join("; ")
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn assert_submission_error_contains(error: &eyre::Report, expected: &str, stage: &str) {
    let message = format!("{error:#}");
    assert!(
        message.contains(expected),
        "{stage}: expected rejection containing `{expected}`, got `{message}`"
    );
}

// Return the builder before native genesis validation needs the test stack.
#[inline(never)]
fn contract_owner_lifecycle_builder() -> NetworkBuilder {
    let register_permission: Permission = CanManageSmartContractCode.into();
    NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(4))
        .with_npos_consensus()
        .with_genesis_instruction(Grant::account_permission(
            register_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            Permission::from(contract_alias_management_permission(
                "owner_lifecycle_four_peer",
            )),
            iroha_test_samples::ALICE_ID.clone(),
        ))
}

#[test]
fn contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers() -> Result<()> {
    integration_tests::sync::run_current_thread_network_test(run_contract_owner_lifecycle)
}

async fn run_contract_owner_lifecycle() -> Result<()> {
    let builder = contract_owner_lifecycle_builder();
    let context = stringify!(contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers);
    let network = Box::pin(sandbox::start_network_async_or_skip(builder, context)).await?;
    let Some(network) = sandbox::enforce_network_start_requirement(network, context)? else {
        return Ok(());
    };
    Box::pin(exercise_contract_owner_lifecycle(network)).await
}

async fn exercise_contract_owner_lifecycle(network: sandbox::SerializedNetwork) -> Result<()> {
    assert_eq!(network.peers().len(), 4, "test requires four voting peers");
    let handshake = signed_consensus_handshake(&network)?;
    handshake
        .validate()
        .map_err(|error| eyre!("invalid signed consensus handshake: {error}"))?;
    assert_eq!(handshake.mode, SumeragiConsensusMode::Npos);
    assert_eq!(
        handshake.sumeragi_context.da_layout,
        recommended_data_availability_layout(),
        "contract lifecycle gate requires the signed mandatory DA layout"
    );
    network.ensure_blocks(1).await?;

    let alice = network.peers()[0].client_for(
        &iroha_test_samples::ALICE_ID,
        iroha_test_samples::ALICE_KEYPAIR.private_key().clone(),
    );
    let bob = network.peers()[1].client_for(
        &iroha_test_samples::BOB_ID,
        iroha_test_samples::BOB_KEYPAIR.private_key().clone(),
    );
    let artifact = minimal_contract_artifact();
    let verified = ivm::verify_contract_artifact(&artifact)
        .map_err(|error| eyre!("verify lifecycle test artifact: {error}"))?;
    let code_hash = verified.code_hash;
    let code_hash_hex = hex::encode(code_hash.as_ref());
    let alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "owner_lifecycle_four_peer",
        None,
        "universal",
    )?;
    let (contract_address, _, _, _) = read_on_dedicated_thread({
        let alice = alice.clone();
        move || deploy_contract_locally_signed(&alice, &artifact, alias)
    })
    .await?;
    let submit = |client: &iroha::blocking::Client, instruction: InstructionBox| {
        let client = client.clone();
        async move {
            read_on_dedicated_thread(move || {
                client.submit(instruction, FeePaymentIntent::authority(Vec::new(), None))
            })
            .await
        }
    };

    let direct_active = ContractLifecycleSnapshot {
        version: 1,
        active: true,
        origin: "direct".to_owned(),
        origin_account: iroha_test_samples::ALICE_ID.to_string(),
        owner: iroha_test_samples::ALICE_ID.to_string(),
        pending_owner: None,
        parliament_delegated: false,
        active_code_hash_hex: Some(code_hash_hex.clone()),
        revision: 1,
        emergency_hold_present: false,
        emergency_hold_active: false,
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &direct_active,
        "direct deployment lifecycle",
    )
    .await?;

    let unauthorized = submit(
        &bob,
        DeactivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            reason: Some("unauthorized takeover attempt".to_owned()),
        }
        .into(),
    )
    .await
    .expect_err("a non-owner must not deactivate the contract");
    assert_submission_error_contains(
        &unauthorized,
        "only the current account owner may deactivate",
        "non-owner deactivation",
    );
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &direct_active,
        "non-owner deactivation rollback",
    )
    .await?;

    submit(
        &alice,
        DeactivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            reason: Some("owner maintenance".to_owned()),
        }
        .into(),
    )
    .await?;
    let inactive_revision_2 = ContractLifecycleSnapshot {
        active: false,
        active_code_hash_hex: None,
        revision: 2,
        ..direct_active.clone()
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &inactive_revision_2,
        "owner deactivation",
    )
    .await?;

    let stale_activation = submit(
        &alice,
        ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        }
        .into(),
    )
    .await
    .expect_err("a consumed lifecycle revision must reject activation");
    assert_submission_error_contains(
        &stale_activation,
        "stale contract lifecycle revision",
        "stale owner activation",
    );

    submit(
        &alice,
        SetContractParliamentDelegation {
            contract_address: contract_address.clone(),
            expected_revision: 2,
            delegated: true,
        }
        .into(),
    )
    .await?;
    let delegated_revision_3 = ContractLifecycleSnapshot {
        parliament_delegated: true,
        revision: 3,
        ..inactive_revision_2.clone()
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &delegated_revision_3,
        "Parliament delegation",
    )
    .await?;

    submit(
        &alice,
        SetContractParliamentDelegation {
            contract_address: contract_address.clone(),
            expected_revision: 3,
            delegated: false,
        }
        .into(),
    )
    .await?;
    let revoked_revision_4 = ContractLifecycleSnapshot {
        parliament_delegated: false,
        revision: 4,
        ..delegated_revision_3
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &revoked_revision_4,
        "Parliament delegation revocation",
    )
    .await?;

    submit(
        &alice,
        OfferContractOwnership {
            contract_address: contract_address.clone(),
            expected_revision: 4,
            new_owner: ContractLifecycleOwnerV1::Account(iroha_test_samples::BOB_ID.clone()),
        }
        .into(),
    )
    .await?;
    let offered_revision_5 = ContractLifecycleSnapshot {
        pending_owner: Some(iroha_test_samples::BOB_ID.to_string()),
        revision: 5,
        ..revoked_revision_4
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &offered_revision_5,
        "two-party ownership offer",
    )
    .await?;

    let wrong_acceptor = submit(
        &alice,
        AcceptContractOwnership {
            contract_address: contract_address.clone(),
            expected_revision: 5,
        }
        .into(),
    )
    .await
    .expect_err("the current owner cannot accept an offer made to another account");
    assert_submission_error_contains(
        &wrong_acceptor,
        "authority is not the pending account owner",
        "wrong ownership acceptor",
    );
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &offered_revision_5,
        "wrong ownership acceptor rollback",
    )
    .await?;

    submit(
        &bob,
        AcceptContractOwnership {
            contract_address: contract_address.clone(),
            expected_revision: 5,
        }
        .into(),
    )
    .await?;
    let transferred_revision_6 = ContractLifecycleSnapshot {
        owner: iroha_test_samples::BOB_ID.to_string(),
        pending_owner: None,
        parliament_delegated: false,
        revision: 6,
        ..offered_revision_5
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &transferred_revision_6,
        "two-party ownership acceptance",
    )
    .await?;

    let former_owner = submit(
        &alice,
        ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 6,
            code_hash,
        }
        .into(),
    )
    .await
    .expect_err("the former owner must not reactivate the transferred contract");
    assert_submission_error_contains(
        &former_owner,
        "only the current account owner may activate",
        "former-owner activation",
    );

    submit(
        &bob,
        ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 6,
            code_hash,
        }
        .into(),
    )
    .await?;
    let bob_active_revision_7 = ContractLifecycleSnapshot {
        active: true,
        active_code_hash_hex: Some(code_hash_hex),
        revision: 7,
        ..transferred_revision_6
    };
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &bob_active_revision_7,
        "new-owner activation",
    )
    .await?;

    let stale_deactivation = submit(
        &bob,
        DeactivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 6,
            reason: Some("stale replay".to_owned()),
        }
        .into(),
    )
    .await
    .expect_err("the activation revision must not be replayable");
    assert_submission_error_contains(
        &stale_deactivation,
        "stale contract lifecycle revision",
        "stale new-owner deactivation",
    );
    wait_for_contract_lifecycle_on_all_peers(
        &network,
        &contract_address,
        &bob_active_revision_7,
        "stale new-owner deactivation rollback",
    )
    .await
}

fn manifest_response_code_hash(manifest: &norito::json::Value) -> Result<Hash> {
    let value = manifest
        .get("code_hash")
        .ok_or_else(|| eyre!("contract manifest is missing its typed code_hash"))?;
    // ContractManifest owns a typed Hash. Only the response's separate
    // convenience field uses bare hexadecimal text.
    norito::json::from_value(value.clone()).map_err(Into::into)
}

#[test]
fn manifest_response_code_hash_preserves_canonical_hash_identity() {
    let artifact = minimal_contract_artifact();
    let verified = ivm::verify_contract_artifact(&artifact).unwrap();
    let mut manifest = norito::json::to_value(&verified.manifest).unwrap();
    assert_eq!(
        manifest_response_code_hash(&manifest).unwrap(),
        verified.code_hash
    );
    let norito::json::Value::Object(fields) = &mut manifest else {
        panic!("manifest must serialize as an object");
    };
    fields.insert(
        "code_hash".to_owned(),
        norito::json::Value::String(hex::encode(verified.code_hash.as_ref())),
    );
    assert!(
        manifest_response_code_hash(&manifest).is_err(),
        "typed manifest hashes must not accept the bare convenience representation"
    );
    let norito::json::Value::Object(fields) = &mut manifest else {
        unreachable!()
    };
    fields.insert("code_hash".to_owned(), norito::json::Value::Null);
    assert!(manifest_response_code_hash(&manifest).is_err());
    let norito::json::Value::Object(fields) = &mut manifest else {
        unreachable!()
    };
    fields.remove("code_hash");
    assert!(manifest_response_code_hash(&manifest).is_err());
    let other = Hash::new(b"another contract artifact");
    let norito::json::Value::Object(fields) = &mut manifest else {
        unreachable!()
    };
    fields.insert(
        "code_hash".to_owned(),
        norito::json::to_value(&other).unwrap(),
    );
    assert_eq!(manifest_response_code_hash(&manifest).unwrap(), other);
    assert_ne!(
        manifest_response_code_hash(&manifest).unwrap(),
        verified.code_hash
    );
}

#[inline(never)]
fn contract_manifest_builder() -> NetworkBuilder {
    // Grant CanManageSmartContractCode to Alice in genesis so she can deploy contracts.
    let permission: Permission = CanManageSmartContractCode.into();
    NetworkBuilder::new()
        .with_min_peers(4)
        // Keep pipeline timings short to ensure the deploy transaction is flushed promptly.
        .with_block_cadence(std::time::Duration::from_secs(4))
        .with_config_layer(|layer| {
            // Surface more detail if the pipeline stalls while registering the contract.
            layer.write(["logger", "level"], "TRACE").write(
                ["logger", "filter"],
                "iroha_core::sumeragi=trace,iroha_core::queue=trace,iroha_core::smartcontracts=trace,iroha_core::tx=trace",
            );
        })
        .with_genesis_instruction(Grant::account_permission(
            permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            Permission::from(contract_alias_management_permission("deploy_test")),
            iroha_test_samples::ALICE_ID.clone(),
        ))
}

#[tokio::test]
async fn deploy_and_get_contract_manifest_via_torii() -> Result<()> {
    let builder = contract_manifest_builder();
    let context = stringify!(deploy_and_get_contract_manifest_via_torii);
    let Some(network) = Box::pin(sandbox::start_network_async_or_skip(builder, context)).await?
    else {
        return Ok(());
    };
    Box::pin(exercise_contract_manifest(network)).await
}

async fn exercise_contract_manifest(network: sandbox::SerializedNetwork) -> Result<()> {
    let client = network.client();
    // Wait for genesis to be committed before submitting additional transactions
    network.ensure_blocks(1).await?;
    let code_bytes = minimal_contract_artifact();
    let artifact_id = iroha_data_model::smart_contract::ContractArtifactId::new(
        DataSpaceId::UNIVERSAL,
        iroha_data_model::smart_contract::contract_code_hash(&code_bytes),
    );
    let contract_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "deploy_test",
        None,
        "universal",
    )
    .expect("contract alias");
    let (_, code_hash_hex, _, _) = read_on_dedicated_thread({
        let client = client.clone();
        move || deploy_contract_locally_signed(&client, &code_bytes, contract_alias)
    })
    .await?;
    // Poll status until we see the deploy transaction committed
    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    let mut status = None;
    let mut last_status_error: Option<String> = None;
    while Instant::now() < deadline {
        match client.client().status().get().await {
            Ok(current) => {
                let non_empty = current.blocks_non_empty;
                status = Some(current);
                last_status_error = None;
                if non_empty >= 2 {
                    break;
                }
            }
            Err(err) => {
                last_status_error = Some(err.to_string());
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let status = status.ok_or_else(|| {
        eyre!(
            "failed to fetch status before deadline{}",
            last_status_error
                .as_deref()
                .map(|err| format!("; last error: {err}"))
                .unwrap_or_default()
        )
    })?;
    if status.blocks_non_empty < 2 {
        return Err(eyre!(
            "expected blocks_non_empty>=2 after manifest registration, got {} (blocks {}, queue {}, approved {}, rejected {}; last status error: {})",
            status.blocks_non_empty,
            status.blocks,
            status.queue_size,
            status.txs_approved,
            status.txs_rejected,
            last_status_error.as_deref().unwrap_or("none")
        ));
    }
    // Deployment has applied on this peer. Read its exact data space artifact
    // through the bounded, account-signed manifest endpoint.
    let expected_network = norito::json::to_value(client.client().network_id())?;
    let expected_artifact = norito::json::to_value(&artifact_id)?;
    let got = read_on_dedicated_thread({
        let client = client.clone();
        move || client.client().get_contract_manifest_json(&artifact_id)
    })
    .await?;
    assert_eq!(got.get("network_id"), Some(&expected_network));
    assert_eq!(got.get("artifact_id"), Some(&expected_artifact));
    // Validate manifest present and code_bytes absent
    let (got_manifest, got_bytes) = match &got {
        norito::json::Value::Object(m) => (
            m.get("manifest")
                .cloned()
                .unwrap_or(norito::json::Value::Null),
            m.get("code_bytes")
                .cloned()
                .unwrap_or(norito::json::Value::Null),
        ),
        _ => (norito::json::Value::Null, norito::json::Value::Null),
    };
    let got_code = manifest_response_code_hash(&got_manifest)?;
    assert_eq!(got_code, artifact_id.code_hash);
    assert_eq!(hex::encode(got_code.as_ref()), code_hash_hex);
    assert!(got_bytes.is_null(), "code_bytes must be null/absent");
    Ok(())
}
async fn prepare_dynamic_counter_call(
    client: &iroha::blocking::Client,
    artifact: &[u8],
    address: &ContractAddress,
    entrypoint: &str,
    key: i64,
    delta: i64,
    creation_time_ms: u64,
) -> Result<iroha::client::PreparedTransactionPayload> {
    use base64::Engine as _;

    let account = client.account_client();
    let payload = dynamic_counter_args(key, delta);
    let intent = dynamic_counter_call_intent(artifact, address, entrypoint, &payload);
    let draft = account
        .post_contract_call_json(
            account.authority(),
            None,
            Some(address),
            None,
            entrypoint,
            Some(&payload),
            None,
            Some(creation_time_ms),
            None,
            &FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(100_000)),
            &intent,
        )
        .await?;
    // The SDK has checked the draft and signing message against the trusted intent.
    let encoded = draft["transaction_payload_b64"]
        .as_str()
        .ok_or_else(|| eyre!("validated `{entrypoint}` draft has no payload"))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded)?;
    let builder = TransactionBuilder::decode_payload(&bytes)?;
    let signed = account.sign_transaction(builder.into_payload()?)?;
    assert_eq!(
        TransactionBuilder::from_payload(signed.payload().clone())?.encode_payload(),
        bytes
    );
    Ok(iroha::client::PreparedTransactionPayload::from_transaction(
        &signed,
    ))
}

#[inline(never)]
fn dynamic_contract_writes_builder(drift_ms: u64) -> NetworkBuilder {
    let register_permission: Permission = CanManageSmartContractCode.into();
    let alice_enact_permission: Permission = CanEnactGovernance.into();
    let bob_enact_permission: Permission = CanEnactGovernance.into();
    NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(4))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::MaxClockDriftMs(drift_ms),
        )))
        .with_config_layer(|layer| {
            layer
                .write(["pipeline", "parallel_overlay"], true)
                .write(["pipeline", "parallel_apply"], true)
                .write(["pipeline", "workers"], 2_i64);
        })
        .with_genesis_instruction(Grant::account_permission(
            register_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            Permission::from(contract_alias_management_permission(
                "dynamic_access_counter",
            )),
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            alice_enact_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            bob_enact_permission,
            iroha_test_samples::BOB_ID.clone(),
        ))
}

#[tokio::test]
async fn dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers() -> Result<()> {
    // Allow the two signed calls to reach all proposers before their common
    // creation floor. This parameter belongs to this fixture's signed genesis.
    const DRIFT_MS: u64 = 10_000;
    let builder = dynamic_contract_writes_builder(DRIFT_MS);
    let context = stringify!(dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers);
    let network = Box::pin(sandbox::start_network_async_or_skip(builder, context)).await?;
    let Some(network) = sandbox::enforce_network_start_requirement(network, context)? else {
        return Ok(());
    };
    Box::pin(exercise_dynamic_contract_writes(network, DRIFT_MS)).await
}

async fn exercise_dynamic_contract_writes(
    network: sandbox::SerializedNetwork,
    drift_ms: u64,
) -> Result<()> {
    use futures_util::future::{join_all, try_join_all};
    use std::time::{SystemTime, UNIX_EPOCH};

    assert_eq!(network.peers().len(), 4, "test requires four voting peers");
    network.ensure_blocks(1).await?;
    let alice_client = network.peers()[0].client();
    let bob_client = network.peers()[1].client_for(
        &iroha_test_samples::BOB_ID,
        iroha_test_samples::BOB_KEYPAIR.private_key().clone(),
    );
    let http = integration_tests::http::client();
    // The unsigned contract draft is quoted against a recorded controller.
    // Deployment records Alice's. Commit Bob's witness first without touching
    // the counter, then wait for the later deployment on all four peers.
    read_on_dedicated_thread({
        let bob = bob_client.clone();
        move || {
            bob.submit(
                iroha::data_model::isi::Log::new(
                    iroha::data_model::Level::INFO,
                    "dynamic counter helper caller".to_owned(),
                ),
                FeePaymentIntent::authority(Vec::new(), None),
            )
        }
    })
    .await?;
    let artifact = dynamic_access_counter_artifact();
    let (contract_address, _, deploy_height) = deploy_contract_artifact(
        &alice_client,
        &artifact,
        "dynamic_access_counter",
        "deploy dynamic-access counter",
    )
    .await?;
    network.ensure_blocks(deploy_height).await?;
    // Kura can store a block before a peer publishes the applied State.
    for peer in network.peers() {
        wait_for_contract_applied_height(peer, deploy_height, network.sync_timeout()).await?;
    }
    // A transport batch alone cannot guarantee joint proposal eligibility.
    // Probe capabilities first, then request both verified drafts for the
    // same future instant (Sumeragi CT3) and deliver the pair to every voter.
    let voters: Vec<_> = network
        .validators()
        .iter()
        .map(|peer| peer.client())
        .collect();
    assert_eq!(voters.len(), 4);
    try_join_all(
        voters
            .iter()
            .map(|voter| voter.client().refresh_capabilities()),
    )
    .await?;
    let mut previous_height = deploy_height;
    let mut expected = std::collections::BTreeMap::<i64, i64>::new();
    // First force a write conflict. Then exercise two independent storage keys
    // on the same contract through the same direct and helper entrypoints.
    for [(alice_key, alice_delta), (bob_key, bob_delta)] in [[(7, 3), (7, 5)], [(8, 11), (9, 13)]] {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let due = u64::try_from(now.as_millis())?
            .checked_add(drift_ms * 3 / 4)
            .ok_or_else(|| eyre!("dynamic counter creation time overflow"))?;
        let (alice, bob) = tokio::try_join!(
            prepare_dynamic_counter_call(
                &alice_client,
                &artifact,
                &contract_address,
                "bump_direct",
                alice_key,
                alice_delta,
                due
            ),
            prepare_dynamic_counter_call(
                &bob_client,
                &artifact,
                &contract_address,
                "bump_via_helper",
                bob_key,
                bob_delta,
                due
            ),
        )?;
        let hashes = [alice.hash(), bob.hash()];
        assert_ne!(
            hashes[0], hashes[1],
            "the two signed calls must be distinct"
        );
        let pair = [alice, bob];
        let replies = join_all(voters.iter().map(|voter| {
            voter
                .account_client()
                .submit_prepared_transaction_payload_batch(&pair)
        }))
        .await;
        for (index, reply) in replies.into_iter().enumerate() {
            assert_eq!(
                reply?, hashes,
                "validator {index} changed transaction identities"
            );
        }
        eyre::ensure!(
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() < u128::from(due),
            "joint admission did not finish before the signed creation floor"
        );
        let (alice_block_height, bob_block_height) = tokio::try_join!(
            wait_for_tx_applied(
                alice_client.client(),
                hashes[0],
                Duration::from_secs(60),
                "direct dynamic bump",
            ),
            wait_for_tx_applied(
                bob_client.client(),
                hashes[1],
                Duration::from_secs(60),
                "helper-hidden dynamic bump",
            ),
        )?;
        assert_eq!(
            alice_block_height, bob_block_height,
            "concurrent counter calls must be observed in the same committed block"
        );
        assert!(
            alice_block_height > previous_height,
            "the next round must commit in a fresh block"
        );
        previous_height = alice_block_height;
        network.ensure_blocks(alice_block_height).await?;
        for hash in hashes {
            verify_contract_finality_everywhere(&network, alice_block_height, Some(hash.into()))
                .await?;
        }

        // Recheck previous keys too. A disjoint write must not overwrite an old key.
        *expected.entry(alice_key).or_default() += alice_delta;
        *expected.entry(bob_key).or_default() += bob_delta;
        let mut peer_values = Vec::with_capacity(network.peers().len());
        for peer in network.peers() {
            wait_for_contract_applied_height(peer, alice_block_height, network.sync_timeout())
                .await?;
            let peer_client = peer.client();
            let mut values = Vec::with_capacity(expected.len());
            for (&key, &amount) in &expected {
                let value = contract_state_json_value(
                    &http,
                    peer_client.client().endpoint(),
                    &contract_address,
                    &format!("Counters/{key}"),
                )
                .await?;
                assert_eq!(
                    value,
                    norito::json::Value::from(amount.to_string()),
                    "counter {key} lost an update or a different key was overwritten at height {alice_block_height}"
                );
                values.push(value);
            }
            peer_values.push(values);
        }
        assert!(
            peer_values.windows(2).all(|pair| pair[0] == pair[1]),
            "contract state differs across voting peers: {peer_values:?}"
        );
        eprintln!(
            "\nKOTODAMA_COUNTER height={alice_block_height} alice={} bob={} keys={alice_key},{bob_key} values={},{} validators={}",
            hex::encode(hashes[0].as_ref()),
            hex::encode(hashes[1].as_ref()),
            expected[&alice_key],
            expected[&bob_key],
            peer_values.len(),
        );
    }
    Ok(())
}

// Release the fixture's construction frame before the native genesis checks run.
#[inline(never)]
fn typed_core_query_pagination_builder() -> Result<NetworkBuilder> {
    let seeded_accounts = (0..6)
        .map(|index| {
            KeyPair::try_from_seed(
                format!("typed-core-query-account-{index}").into_bytes(),
                Algorithm::Ed25519,
            )
            .expect("derive deterministic typed-query account keypair")
            .public_key()
            .clone()
        })
        .map(AccountId::new)
        .collect::<Vec<_>>();
    let register_permission: Permission = CanManageSmartContractCode.into();
    let manage_alias_permission: Permission = CanManageAccountAlias {
        scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
    }
    .into();
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(4))
        .with_npos_consensus()
        .with_config_layer(|layer| {
            layer
                .write(["nexus", "lane_count"], 1i64)
                // Contract views share the public contract-route limiter with
                // deployments. This gate deliberately walks every typed page
                // on every peer in a tight sequence, so give the semantic test
                // a deterministic budget instead of depending on token refill
                // timing between otherwise single-pass page requests.
                .write(["torii", "deploy_rate_per_origin_per_sec"], 10_000i64)
                .write(["torii", "deploy_burst_per_origin"], 10_000i64);
        })
        .with_genesis_instruction(Grant::account_permission(
            register_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            manage_alias_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ));
    for account_id in &seeded_accounts {
        builder =
            builder.with_genesis_instruction(Register::account(Account::new(account_id.clone())));
    }
    for index in 0_u64..6 {
        let domain_id = DomainId::try_new(format!("typed-query-{index}"), "universal")?;
        let asset_definition_id = AssetDefinitionId::derive_from_components(
            domain_id.clone(),
            format!("coin{index}").parse()?,
        );
        let asset_id = AssetId::new(
            asset_definition_id.clone(),
            iroha_test_samples::ALICE_ID.clone(),
        );
        let nft_id = NftId::new(domain_id.clone(), format!("item{index}").parse()?);
        builder = builder
            .with_genesis_instruction(Register::domain(Domain::new(domain_id)))
            .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
                asset_definition_id.clone(),
                format!("Typed query asset {index}"),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                None,
            )))
            .with_genesis_instruction(Mint::asset_quantity(index + 1, asset_id))
            .with_genesis_instruction(Register::nft(Nft::new(nft_id, Metadata::default())));
    }
    Ok(builder)
}

#[test]
fn typed_core_query_pagination_is_deterministic_on_four_peers() -> Result<()> {
    let context = stringify!(typed_core_query_pagination_is_deterministic_on_four_peers);
    iroha_test_network::run_on_network_test_stack(
        context,
        &mut tokio::runtime::Builder::new_current_thread(),
        move || run_typed_core_query_pagination(context),
    )
}

async fn run_typed_core_query_pagination(context: &'static str) -> Result<()> {
    let builder = typed_core_query_pagination_builder()?;
    let network = Box::pin(sandbox::start_network_async_or_skip(builder, context)).await?;
    let Some(network) = sandbox::enforce_network_start_requirement(network, context)? else {
        return Ok(());
    };
    Box::pin(exercise_typed_core_query_pagination(network)).await
}

async fn exercise_typed_core_query_pagination(network: sandbox::SerializedNetwork) -> Result<()> {
    const CURSOR_PAGE_LIMIT: i64 = 3;
    assert_eq!(network.peers().len(), 4, "test requires four voting peers");
    let handshake = signed_consensus_handshake(&network)?;
    handshake
        .validate()
        .map_err(|error| eyre!("invalid signed consensus handshake: {error}"))?;
    assert_eq!(
        handshake.mode,
        SumeragiConsensusMode::Npos,
        "typed-query pagination gate requires the Sora NPoS profile"
    );
    assert_eq!(
        handshake.sumeragi_context.da_layout,
        recommended_data_availability_layout(),
        "typed-query pagination gate requires the signed mandatory DA layout"
    );
    network.ensure_blocks(1).await?;
    let deploy_client = network.peers()[0].client();
    let http = integration_tests::http::client();
    let (contract_address, deployment_tx_hash, deploy_height) = deploy_contract_artifact(
        &deploy_client,
        &typed_core_query_pager_artifact(),
        "typed_core_query_pager",
        "deploy typed core-query pager",
    )
    .await?;
    network.ensure_blocks(deploy_height).await?;
    verify_contract_finality_everywhere(&network, deploy_height, Some(deployment_tx_hash)).await?;
    // Bounded Explorer collections use the native typed-key order and signed
    // account visibility, providing an independent remote reference for the
    // contract's five typed page projections.
    let account = deploy_client.account_client();
    let account_ids =
        bounded_core_collection_ids::<AccountId>(&account, Collection::ExplorerAccounts).await?;
    let asset_ids =
        bounded_core_collection_ids::<AssetId>(&account, Collection::ExplorerAssets).await?;
    let asset_definition_ids = bounded_core_collection_ids::<AssetDefinitionId>(
        &account,
        Collection::ExplorerAssetDefinitions,
    )
    .await?;
    let domain_ids =
        bounded_core_collection_ids::<DomainId>(&account, Collection::ExplorerDomains).await?;
    let nft_ids = bounded_core_collection_ids::<NftId>(&account, Collection::ExplorerNfts).await?;
    assert_canonical_query_order(&account_ids, "account");
    assert_canonical_query_order(&asset_ids, "asset");
    assert_canonical_query_order(&asset_definition_ids, "asset-definition");
    assert_canonical_query_order(&domain_ids, "domain");
    assert_canonical_query_order(&nft_ids, "NFT");
    let families: [(&str, &str, Vec<String>, &[&str]); 5] = [
        (
            "accounts",
            "AccountView",
            account_ids.into_iter().map(|id| id.to_string()).collect(),
            &["id", "metadata"],
        ),
        (
            "assets",
            "AssetView",
            asset_ids.into_iter().map(|id| id.to_string()).collect(),
            &["id", "amount"],
        ),
        (
            "asset_definitions",
            "AssetDefinitionView",
            asset_definition_ids
                .into_iter()
                .map(|id| id.to_string())
                .collect(),
            &[
                "id",
                "name",
                "description",
                "owned_by",
                "total_quantity",
                "numeric_scale",
                "metadata",
            ],
        ),
        (
            "domains",
            "DomainView",
            domain_ids.into_iter().map(|id| id.to_string()).collect(),
            &["id", "owned_by", "metadata"],
        ),
        (
            "nfts",
            "NftView",
            nft_ids.into_iter().map(|id| id.to_string()).collect(),
            &["id", "owned_by", "content"],
        ),
    ];
    for (entrypoint, _, expected_ids, _) in &families {
        assert!(
            (6..=64).contains(&expected_ids.len()),
            "the {entrypoint} fixture must fit one bounded page and contain two partial pages; \
             found {} entities",
            expected_ids.len()
        );
    }
    let mut peer_results = Vec::with_capacity(network.peers().len());
    for peer in network.peers() {
        let mut family_pages = Vec::with_capacity(families.len());
        for (entrypoint, view_name, expected_ids, _) in &families {
            let expected_cursor_pages = expected_ids
                .len()
                .div_ceil(usize::try_from(CURSOR_PAGE_LIMIT).expect("positive page limit"));
            let mut pages = Vec::with_capacity(expected_cursor_pages + 1);
            let mut offset = 0_i64;
            loop {
                if pages.len() >= expected_cursor_pages {
                    return Err(eyre!(
                        "{entrypoint} cursor walk did not terminate within \
                         {expected_cursor_pages} pages"
                    ));
                }
                let page = invoke_typed_core_query_page(
                    peer.client(),
                    &contract_address,
                    entrypoint,
                    offset,
                    CURSOR_PAGE_LIMIT,
                )
                .await?;
                let (_, next_offset) = typed_query_page_parts(&page, view_name)?;
                pages.push(page);
                let Some(next_offset) = next_offset else {
                    break;
                };
                if next_offset <= offset {
                    return Err(eyre!(
                        "{entrypoint} cursor did not advance strictly: \
                         current={offset}, next={next_offset}"
                    ));
                }
                offset = next_offset;
            }
            pages.push(
                invoke_typed_core_query_page(peer.client(), &contract_address, entrypoint, 0, 64)
                    .await?,
            );
            family_pages.push(pages);
        }
        peer_results.push(family_pages);
    }
    assert!(
        peer_results.windows(2).all(|pair| pair[0] == pair[1]),
        "typed page projections for the five core entity families differ across voting peers: \
         {peer_results:?}"
    );
    let canonical_families = peer_results
        .first()
        .ok_or_else(|| eyre!("four-peer fixture returned no peer results"))?;
    for (family_index, (entrypoint, view_name, expected_ids, expected_fields)) in
        families.iter().enumerate()
    {
        let pages = &canonical_families[family_index];
        let (all_page, cursor_pages) = pages
            .split_last()
            .ok_or_else(|| eyre!("{entrypoint} returned no typed pages"))?;
        let mut walked_ids = Vec::with_capacity(expected_ids.len());
        let mut expected_offset = 0_usize;
        for (page_index, page) in cursor_pages.iter().enumerate() {
            let (page_ids, next_offset) = typed_query_page_parts(page, view_name)?;
            let expected_end = expected_offset
                .saturating_add(
                    usize::try_from(CURSOR_PAGE_LIMIT).expect("positive cursor page limit"),
                )
                .min(expected_ids.len());
            assert_eq!(
                page_ids.as_slice(),
                &expected_ids[expected_offset..expected_end],
                "{entrypoint} cursor page {page_index} must preserve canonical ID order"
            );
            let expected_next = (expected_end < expected_ids.len())
                .then(|| i64::try_from(expected_end).expect("fixture length fits in i64"));
            assert_eq!(
                next_offset, expected_next,
                "{entrypoint} cursor page {page_index} must return its exact continuation"
            );
            assert_typed_query_projection(page, view_name, expected_fields)?;
            walked_ids.extend(page_ids);
            expected_offset = expected_end;
        }
        assert_eq!(
            walked_ids.as_slice(),
            expected_ids.as_slice(),
            "{entrypoint} cursor walk must return every canonical ID exactly once"
        );
        let (all_ids, all_next) = typed_query_page_parts(all_page, view_name)?;
        assert_eq!(
            &all_ids, expected_ids,
            "{entrypoint} maximum bounded page must include the complete fixture"
        );
        assert_eq!(
            all_next, None,
            "{entrypoint} final bounded page must return Option::none"
        );
        assert_typed_query_projection(all_page, view_name, expected_fields)?;
    }
    for (entrypoint, _, _, _) in &families {
        let entrypoint = *entrypoint;
        // Single-view failures use the public ErrorEnvelope. A bounded view
        // batch retains per-item VM diagnostics from the same
        // evaluate_contract_view_request owner, with identical authority,
        // target, argument strings and per-item gas. Keep both contracts:
        // transport refusal for every single request and exact semantic faults.
        // Batch items have no numeric status field; the single request owns 422.
        let mut batch_rejections = Vec::with_capacity(network.peers().len());
        for peer in network.peers() {
            let peer_client = peer.client();
            let request = typed_core_query_bounds_batch_request(
                peer_client.client().account(),
                &contract_address,
                entrypoint,
            )?;
            let (status, body) = post_signed_contract_request(
                &http,
                &peer_client,
                "v1/contracts/view/batch",
                request,
            )
            .await?;
            assert_eq!(
                status,
                StatusCode::OK,
                "{entrypoint} diagnostic batch failed: {body:?}"
            );
            assert_eq!(
                body.get("ok").and_then(norito::json::Value::as_bool),
                Some(false)
            );
            let items = body
                .get("items")
                .and_then(norito::json::Value::as_array)
                .ok_or_else(|| eyre!("{entrypoint} diagnostic batch has no items: {body:?}"))?;
            assert_eq!(items.len(), INVALID_PAGINATION_BOUNDS.len());
            for (item, (bound_class, _, _, _, _)) in items.iter().zip(INVALID_PAGINATION_BOUNDS) {
                assert_eq!(
                    item.get("request_id").and_then(norito::json::Value::as_str),
                    Some(bound_class)
                );
                assert_eq!(
                    item.get("contract_address"),
                    Some(&norito::json::to_value(&contract_address)?)
                );
                assert!(
                    item.get("result").is_none(),
                    "invalid bounds must not yield a query page"
                );
            }
            batch_rejections.push(items.clone());
        }
        for (bound_index, &(bound_class, offset, limit, expected_trap, expected_message)) in
            INVALID_PAGINATION_BOUNDS.iter().enumerate()
        {
            let mut peer_rejections = Vec::with_capacity(network.peers().len());
            for (peer_index, peer) in network.peers().iter().enumerate() {
                let peer_client = peer.client();
                let (status, body) = post_typed_core_query_page(
                    &http,
                    &peer_client,
                    &contract_address,
                    entrypoint,
                    typed_core_query_page_payload_literals(offset, limit),
                )
                .await?;
                assert_eq!(
                    status,
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "{entrypoint} {bound_class} must be a semantic rejection on every peer: \
                     offset={offset}, limit={limit}, body={body:?}"
                );
                assert_eq!(
                    body,
                    norito::json::to_value(&iroha_torii_shared::ErrorEnvelope::new(
                        "unprocessable_entity",
                        "The request cannot be processed as submitted.",
                    ))?,
                    "{entrypoint} {bound_class} must retain the exact public refusal envelope"
                );
                let body = &batch_rejections[peer_index][bound_index];
                assert_eq!(
                    body.get("ok").and_then(norito::json::Value::as_bool),
                    Some(false),
                    "{entrypoint} {bound_class} rejection must set ok=false: {body:?}"
                );
                let actual_entrypoint = body
                    .get("entrypoint")
                    .and_then(norito::json::Value::as_str)
                    .ok_or_else(|| {
                        eyre!("{entrypoint} {bound_class} rejection has no entrypoint: {body:?}")
                    })?
                    .to_owned();
                assert_eq!(actual_entrypoint, entrypoint);
                let actual_error = body
                    .get("error")
                    .and_then(norito::json::Value::as_str)
                    .ok_or_else(|| {
                        eyre!("{entrypoint} {bound_class} rejection has no error: {body:?}")
                    })?
                    .to_owned();
                assert_eq!(
                    actual_error,
                    format!("contract view execution failed: {expected_message}"),
                    "{entrypoint} {bound_class} returned the wrong semantic fault"
                );
                let diagnostic = body
                    .get("vm_diagnostic")
                    .and_then(norito::json::Value::as_object)
                    .ok_or_else(|| {
                        eyre!("{entrypoint} {bound_class} rejection has no VM diagnostic: {body:?}")
                    })?;
                let actual_trap = diagnostic
                    .get("trap_kind")
                    .and_then(norito::json::Value::as_str)
                    .ok_or_else(|| {
                        eyre!("{entrypoint} {bound_class} rejection has no trap kind: {body:?}")
                    })?
                    .to_owned();
                let actual_message = diagnostic
                    .get("message")
                    .and_then(norito::json::Value::as_str)
                    .ok_or_else(|| {
                        eyre!(
                            "{entrypoint} {bound_class} rejection has no diagnostic message: \
                             {body:?}"
                        )
                    })?
                    .to_owned();
                assert_eq!(actual_trap, expected_trap);
                assert_eq!(actual_message, expected_message);
                peer_rejections.push((
                    status.as_u16(),
                    actual_entrypoint,
                    actual_error,
                    actual_trap,
                    actual_message,
                ));
            }
            assert!(
                peer_rejections.windows(2).all(|pair| pair[0] == pair[1]),
                "{entrypoint} {bound_class} semantic rejection differs across voting peers: \
                 {peer_rejections:?}"
            );
        }
    }
    Ok(())
}
#[test]
fn contract_v1_executes_and_survives_four_peer_native_finality_restart() -> Result<()> {
    run_contract_v1_four_peer_native_finality_restart(
        false,
        stringify!(contract_v1_executes_and_survives_four_peer_native_finality_restart),
    )
}

#[test]
fn contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart()
-> Result<()> {
    run_contract_v1_four_peer_native_finality_restart(
        true,
        stringify!(
            contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart
        ),
    )
}

fn run_contract_v1_four_peer_native_finality_restart(
    registered_in_genesis: bool,
    context: &'static str,
) -> Result<()> {
    iroha_test_network::run_on_network_test_stack(
        context,
        tokio::runtime::Builder::new_multi_thread().worker_threads(4),
        move || contract_v1_four_peer_native_finality_restart_impl(registered_in_genesis, context),
    )
}

async fn contract_v1_four_peer_native_finality_restart_impl(
    registered_in_genesis: bool,
    context: &'static str,
) -> Result<()> {
    const BLOCK_CADENCE_MS: u64 = 8_000;
    let encoding = ManifestEncodingBudget::new()?;
    let register_permission: Permission = CanManageSmartContractCode.into();
    let enact_permission: Permission = CanEnactGovernance.into();
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        // Leave one full signed cadence between full-mesh admission and the
        // first genesis QC wave on shared runners. This matches the existing
        // four-validator multi-QC integration envelope.
        .with_block_cadence(Duration::from_millis(BLOCK_CADENCE_MS))
        // The signed payload retry interval must cover the signed cadence (§9.4).
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::PayloadRetryIntervalMs(
                NonZeroU64::new(BLOCK_CADENCE_MS).expect("nonzero contract probe cadence"),
            ),
        )))
        .with_npos_consensus()
        .with_config_layer(|layer| {
            // Nexus is selected by the canonical lane configuration; V1 has
            // no runtime `nexus.enabled` switch.
            layer
                .write(["nexus", "lane_count"], 1i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1_073_741_824_i64,
                )
                .write(["logger", "level"], "INFO")
                .write(
                    ["logger", "filter"],
                    "iroha_core::sumeragi=trace,iroha_p2p=debug",
                )
                // Keep SoraNet PoW enabled at the
                // production difficulty while bounding full-mesh startup work.
                .write(
                    [
                        "network",
                        "soranet_handshake",
                        "pow",
                        "puzzle",
                        "memory_kib",
                    ],
                    i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "time_cost"],
                    1_i64,
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "lanes"],
                    1_i64,
                );
        })
        .with_genesis_instruction(SetParameter::new(contract_probe_block_gas_parameter()))
        .with_genesis_instruction(Grant::account_permission(
            register_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            enact_permission,
            iroha_test_samples::ALICE_ID.clone(),
        ))
        .with_genesis_instruction(Grant::account_permission(
            Permission::from(contract_alias_management_permission("contract_state_probe")),
            iroha_test_samples::ALICE_ID.clone(),
        ));
    // Genesis can register an artifact without an instance address. Its registrar signs the
    // manifest normally; deployment still waits for the final genesis-derived network identity.
    // This companion leaves the separate upload/register/Commit acceptance gate intact.
    let pre_registered_artifact = if registered_in_genesis {
        let artifact = contract_state_probe_artifact();
        builder = builder
            .with_genesis_keypair(iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR.clone());
        for instruction in contract_probe_genesis_registration(&artifact, &encoding)? {
            builder = builder.with_genesis_instruction(instruction);
        }
        Some(artifact)
    } else {
        None
    };
    let network = sandbox::start_network_async_or_skip(builder, context).await?;
    let Some(network) = sandbox::enforce_network_start_requirement(network, context)? else {
        return Ok(());
    };
    assert_eq!(network.peers().len(), 4, "test requires four voting peers");
    {
        // Both registration modes must carry the exact budget and retry interval in genesis.
        let genesis = network.genesis();
        let expected = contract_probe_block_gas_parameter();
        let Parameter::Custom(expected_custom) = &expected else {
            unreachable!("fixture helper returns a custom parameter");
        };
        let mut block_gas_parameters = Vec::new();
        let mut payload_retry_intervals = Vec::new();
        for transaction in genesis.0.external_transactions() {
            let iroha_data_model::transaction::Executable::Instructions(instructions) =
                transaction.instructions()
            else {
                panic!("every signed genesis transaction must contain inspectable instructions");
            };
            for instruction in instructions {
                let Some(set_parameter) = instruction.as_any().downcast_ref::<SetParameter>()
                else {
                    continue;
                };
                if let Parameter::Custom(custom) = set_parameter.inner()
                    && custom.id() == expected_custom.id()
                {
                    block_gas_parameters.push(set_parameter.inner().clone());
                }
                if let Parameter::Sumeragi(SumeragiParameter::PayloadRetryIntervalMs(interval)) =
                    set_parameter.inner()
                {
                    payload_retry_intervals.push(interval.get());
                }
            }
        }
        assert_eq!(
            block_gas_parameters,
            vec![expected],
            "signed genesis must contain the exact probe block budget once in either scenario",
        );
        assert_eq!(
            payload_retry_intervals,
            vec![BLOCK_CADENCE_MS],
            "signed genesis must contain the cadence-matched payload retry interval once",
        );
    }
    let handshake = signed_consensus_handshake(&network)?;
    handshake
        .validate()
        .map_err(|error| eyre!("invalid signed consensus handshake: {error}"))?;
    assert_eq!(
        handshake.block_cadence_ms.get(),
        BLOCK_CADENCE_MS,
        "contract V1 restart gate must retain its signed block cadence"
    );
    assert_eq!(
        handshake.mode,
        SumeragiConsensusMode::Npos,
        "contract V1 restart gate requires the Sora NPoS profile"
    );
    assert_eq!(
        handshake.sumeragi_context.da_layout,
        recommended_data_availability_layout(),
        "contract V1 restart gate requires the signed mandatory DA layout"
    );
    let client = network.client();
    let http = integration_tests::http::client();
    network.ensure_blocks(1).await?;
    let code_bytes = pre_registered_artifact.unwrap_or_else(contract_state_probe_artifact);
    if registered_in_genesis {
        let verified = ivm::verify_contract_artifact(&code_bytes)
            .map_err(|error| eyre!("verify pre-registered probe: {error}"))?;
        let expected = verified.manifest.try_signed(
            encoding.context(),
            encoding.max_frame_bytes(),
            &iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR,
        )?;
        for peer in network.peers() {
            let reader = peer.client();
            let code_hash = verified.code_hash;
            let actual = read_on_dedicated_thread(move || {
                reader.client().query_single(
                    iroha_data_model::query::smart_contract::FindContractManifestByArtifactId::new(
                        iroha_data_model::smart_contract::ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
                    ),
                ).map_err(Into::into)
            })
            .await?;
            assert_eq!(
                actual, expected,
                "genesis must retain the exact signed manifest on every validator"
            );
        }
    }
    let contract_alias = iroha_data_model::smart_contract::ContractAlias::from_components(
        "contract_state_probe",
        None,
        "universal",
    )
    .expect("contract alias");
    let (contract_address, _, _, deployment_tx_hash) = read_on_dedicated_thread({
        let client = client.clone();
        let code_bytes = code_bytes.clone();
        let contract_alias = contract_alias.clone();
        move || {
            deploy_contract_locally_signed_with_registration(
                &client,
                &code_bytes,
                contract_alias,
                registered_in_genesis,
                Some(&iroha_test_samples::ALICE_ID),
            )
        }
    })
    .await?;
    // Observe state application, then authenticate its original native certificate.
    let deployment_height = wait_for_tx_applied(
        client.client(),
        deployment_tx_hash,
        network.da_commit_quorum_timeout(),
        "contract V1 deployment",
    )
    .await?;
    network.ensure_blocks(deployment_height).await?;
    let deployment_hash = Hash::from(deployment_tx_hash);
    verify_contract_finality_everywhere(&network, deployment_height, Some(deployment_hash)).await?;
    // CommitContractDeployment already activates the address, binds its alias and stages
    // hajimari; its transaction also grants Alice the exact hook invocation token.
    // Pin the address/code in a trusted intent, then sign the SDK's exact quoted
    // transaction locally. No payload is sent for either zero-parameter hook.
    let mut verification_height = deployment_height;
    for (entrypoint, gas_limit) in [
        ("hajimari", 10_000),
        ("verify", CONTRACT_STATE_PROBE_GAS_LIMIT),
    ] {
        let intent = contract_probe_call_intent(
            &code_bytes,
            &contract_address,
            &contract_alias,
            entrypoint,
        )?;
        let response = if registered_in_genesis && entrypoint == "verify" {
            submit_contract_probe_detached(&client, &contract_alias, &intent, gas_limit).await?
        } else {
            client
                .account_client()
                .post_contract_call_json(
                    &iroha_test_samples::ALICE_ID,
                    Some(iroha_test_samples::ALICE_KEYPAIR.private_key()),
                    None,
                    Some(&contract_alias),
                    entrypoint,
                    None,
                    None,
                    None,
                    None,
                    &FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(gas_limit)),
                    &intent,
                )
                .await?
        };
        if response
            .get("submitted")
            .and_then(norito::json::Value::as_bool)
            != Some(true)
        {
            return Err(eyre!(
                "{entrypoint} was not signed locally and submitted: {response:?}"
            ));
        }
        let tx_hash = response
            .get("tx_hash_hex")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| {
                eyre!("{entrypoint} response is missing its exact transaction hash: {response:?}")
            })?;
        // Emit only the locally signed public identity after exact response validation.
        // Observers can follow either submission path without transaction bodies.
        println!(
            "{}",
            contract_probe_call_observation(
                entrypoint,
                tx_hash,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis(),
            )?,
        );
        verification_height = wait_for_tx_applied(
            client.client(),
            tx_hash.parse()?,
            network.da_commit_quorum_timeout(),
            entrypoint,
        )
        .await?;
    }
    // Applied is local to the submitting peer. Compare state only after every
    // validator has applied the exact verification transaction height.
    network.ensure_blocks(verification_height).await?;
    let expected_result = norito::json::Value::from("7".to_owned());
    for (index, peer) in network.peers().iter().enumerate() {
        wait_for_contract_applied_height(peer, verification_height, network.sync_timeout()).await?;
        let decoded =
            contract_view_json_value(peer.client(), &contract_address, "readback").await?;
        assert_eq!(
            decoded, expected_result,
            "peer {index} decoded a non-canonical contract V1 result"
        );
        let stored = contract_state_json_value(
            &http,
            peer.client().client().endpoint(),
            &contract_address,
            "probe_readback",
        )
        .await?;
        assert_eq!(
            stored, expected_result,
            "peer {index} read a divergent contract V1 state value"
        );
    }

    verify_contract_finality_everywhere(&network, verification_height, None).await?;
    let restart_index = network.peers().len() - 1;
    let restart_peer = network.peers()[restart_index].clone();
    let config_layers = network.config_layers().collect::<Vec<_>>();
    let mut healthy_heights = Vec::with_capacity(restart_index);
    for peer in network.peers().iter().take(restart_index) {
        let timeout = peer.client().client().torii_request_timeout();
        let status = crate::status_poll::read_once(timeout, || peer.status()).await?;
        healthy_heights.push(status.blocks);
    }
    let recovery_height = healthy_heights
        .into_iter()
        .max()
        .ok_or_else(|| eyre!("contract V1 restart gate has no healthy peer height"))?;
    assert!(
        restart_peer.shutdown_if_started().await,
        "selected contract V1 peer was not running before restart"
    );
    tokio::time::timeout(
        network.peer_startup_timeout(),
        restart_peer.start_checked(config_layers.iter(), None),
    )
    .await
    .map_err(|_| eyre!("contract V1 peer restart exceeded the startup timeout"))??;
    tokio::time::timeout(
        network.sync_timeout(),
        restart_peer.once_block(recovery_height),
    )
    .await
    .map_err(|_| {
        eyre!(
            "restarted contract V1 peer did not recover height {recovery_height} within {:?}",
            network.sync_timeout()
        )
    })?;
    // A durable block journal can satisfy once_block before replay has rebuilt world state.
    // The authoritative status endpoint must confirm applied recovery before contract reads.
    wait_for_contract_applied_height(&restart_peer, recovery_height, network.sync_timeout())
        .await?;
    let restarted_result =
        contract_view_json_value(restart_peer.client(), &contract_address, "readback").await?;
    assert_eq!(
        restarted_result, expected_result,
        "restarted peer decoded a different contract V1 result"
    );
    let restarted_state = contract_state_json_value(
        &http,
        restart_peer.client().client().endpoint(),
        &contract_address,
        "probe_readback",
    )
    .await?;
    assert_eq!(
        restarted_state, expected_result,
        "restarted peer did not recover the contract V1 state value"
    );
    Ok(())
}
