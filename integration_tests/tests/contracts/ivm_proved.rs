//! Four-validator rejection until the complete IVM execution relation is admitted.
//!
//! A normal contract call establishes a live counter. Fresh signed `IvmProved`
//! requests at every peer must be refused at queue admission with the typed
//! `PRTRY:PROVED_EXECUTION_UNAVAILABLE` code, and State must be unchanged after an
//! Applied barrier. No profile of this release admits proved IVM execution; this case
//! does not claim a complete execution proof.
use super::{
    contract_probe_call_intent, contract_state_json_value, deploy_contract_artifact,
    wait_for_tx_applied,
};
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    blocking::Client,
    client::{AccountTransactionDraft, FeeQuoteRequest},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    Level,
    isi::{Grant, InstructionBox, Log},
    permission::Permission,
    smart_contract::{ContractAddress, ContractAlias},
    transaction::{Executable, FeePaymentIntent, IvmBytecode, IvmProved, SignedTransaction},
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    governance::CanEnactGovernance,
    smart_contract::CanManageSmartContractCode,
};
use iroha_model_base::{metadata::Metadata, topology::DataSpaceId};
use iroha_test_network::{Network, NetworkBuilder, read_on_dedicated_thread};
use iroha_test_samples::ALICE_ID;
use std::{num::NonZeroU32, time::Duration};

const TEST_NAME: &str =
    "four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state";
const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(600);
const PROVED_EXECUTION_UNAVAILABLE_CODE: &str = "PRTRY:PROVED_EXECUTION_UNAVAILABLE";

fn counter_artifact() -> Vec<u8> {
    kotodama_lang::compiler::Compiler::new_with_options(kotodama_lang::compiler::CompilerOptions {
        force_zk: true,
        zk_trace_cycles: core::num::NonZeroU64::new(4_096).expect("non-zero trace bound"),
        ..Default::default()
    })
    .compile_source(
        r#"seiyaku ProvedCounter { import permission "CanEnactGovernance" as CanEnactGovernance;
  state StateMap<int, int> Counters;
  kotoage fn bump() authorize(CanEnactGovernance) {
    let current = Counters.get(7).unwrap_or(0);
    Counters[7] = current + 1;
  }
}"#,
    )
    .expect("compile the real zero-argument counter with the ZK mode bit")
}

fn bounded_client(client: &Client) -> Client {
    integration_tests::sync::rebind_blocking_client(client, |configured| {
        configured.transaction_status_timeout = OBSERVATION_TIMEOUT;
        configured.torii_request_timeout = Duration::from_secs(90);
        configured.transaction_ttl = Some(Duration::from_mins(11));
    })
}

async fn transaction(
    client: &Client,
    executable: Executable,
    metadata: &Metadata,
    fee_payment: &FeePaymentIntent,
    nonce: u32,
) -> Result<SignedTransaction> {
    let account = client.account_client();
    let mut payload = account.prepare_transaction(
        AccountTransactionDraft::new(executable, fee_payment.clone(), metadata.clone())
            .with_time_to_live(Duration::from_mins(11)),
    )?;
    payload.nonce = Some(NonZeroU32::new(nonce).expect("nonzero test nonce"));
    // Quote this exact draft before signing. Core fee_bound_for_admission_payload
    // meters IvmProved using its signed gas limit and overlay count; it does not
    // execute the unavailable relation. A quote/fee failure cannot pass this test.
    let quote = tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        account.quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload }),
    )
    .await
    .map_err(|_| eyre!("exact transaction fee quote timed out"))??;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "fee quote changed selected payer or gas limit"
    );
    payload.fee_payment = quote.intent;
    Ok(account.sign_transaction(payload)?)
}

async fn applied_everywhere(
    network: &Network,
    http: &reqwest::Client,
    hash: HashOf<SignedTransaction>,
    label: &str,
) -> Result<()> {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        let hash = hex::encode(hash.as_ref());
        let mut common_height = None;
        for peer in network.peers() {
            let height = wait_for_tx_applied(
                http,
                peer.client().client().endpoint(),
                &hash,
                OBSERVATION_TIMEOUT,
                label,
            )
            .await?;
            if let Some(expected) = common_height {
                ensure!(height == expected, "validators disagree on Applied height");
            }
            common_height = Some(height);
        }
        Ok(())
    })
    .await
    .map_err(|_| eyre!("{label}: all-peer Applied observations exceeded the shared deadline"))?
}

async fn counter_everywhere(
    network: &Network,
    http: &reqwest::Client,
    address: &ContractAddress,
    expected: &str,
) -> Result<()> {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        for (index, peer) in network.peers().iter().enumerate() {
            let value = contract_state_json_value(
                http,
                peer.client().client().endpoint(),
                address,
                "Counters/7",
            )
            .await?;
            ensure!(
                value == norito::json::Value::from(expected),
                "validator {index} counter changed: {value:?}"
            );
        }
        Ok(())
    })
    .await
    .map_err(|_| eyre!("all-peer counter observations exceeded the shared deadline"))?
}

/// Require the queue's exact HTTP status and single reject-code header.
fn require_queue_refusal(response: &reqwest::Response) -> Result<()> {
    ensure!(
        response.status() == reqwest::StatusCode::BAD_REQUEST,
        "expected HTTP 400 for proved execution, got {}",
        response.status()
    );
    let codes = response.headers().get_all("x-iroha-reject-code");
    ensure!(
        codes
            .iter()
            .map(|value| value.as_bytes())
            .eq([PROVED_EXECUTION_UNAVAILABLE_CODE.as_bytes()]),
        "expected one x-iroha-reject-code header equal to {PROVED_EXECUTION_UNAVAILABLE_CODE}"
    );
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Each rejected case receives its network, client, contract identity, fee and proved inputs explicitly."
)]
async fn rejected_unchanged_everywhere(
    network: &Network,
    http: &reqwest::Client,
    address: &ContractAddress,
    metadata: &Metadata,
    fee_payment: &FeePaymentIntent,
    proved: &IvmProved,
    case: u32,
    label: &str,
) -> Result<()> {
    // Fresh signed identities exercise each peer's ingress without reusing a
    // prior request. Routing may forward admission to an authoritative peer;
    // this does not establish which validator performed the local execution.
    for (index, peer) in network.peers().iter().enumerate() {
        let client = bounded_client(&peer.client());
        let transaction = transaction(
            &client,
            Executable::IvmProved(proved.clone()),
            metadata,
            fee_payment,
            100 + 4 * case + u32::try_from(index)?,
        )
        .await?;
        let url = client
            .client()
            .endpoint()
            .join(iroha_torii_shared::route_catalog::pipeline::TRANSACTION.path())?;
        let response = http
            .post(url)
            .header("Content-Type", "application/x-norito")
            .header("Accept", "application/x-norito")
            .body(transaction.encode_wire_v1()?)
            .send()
            .await?;
        require_queue_refusal(&response)?;
    }
    // An independently Applied barrier rules out stalled validators. Its own
    // ordinary log effect is unrelated to the counter under test.
    let client = bounded_client(&network.client());
    let label_owned = label.to_owned();
    let hash = read_on_dedicated_thread(move || {
        client.submit(
            Log::new(
                Level::INFO,
                format!("IvmProved rejection barrier {label_owned}"),
            ),
            FeePaymentIntent::authority(Vec::new(), None),
        )
    })
    .await?;
    applied_everywhere(network, http, hash, label).await?;
    counter_everywhere(network, http, address, "1").await
}

#[test]
#[ignore = "requires same-candidate daemon and mandatory four-validator rejection observations"]
fn four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state() -> Result<()> {
    ensure!(
        std::env::var("IROHA_TEST_REQUIRE_NETWORK").as_deref() == Ok("1"),
        "this qualification requires IROHA_TEST_REQUIRE_NETWORK=1"
    );
    let worker = std::thread::Builder::new()
        .name(TEST_NAME.into())
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()?
                .block_on(run())
        })?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn run() -> Result<()> {
    let alias = ContractAlias::from_components("proved_counter", None, "universal")?;
    let alias_permission = CanManageAccountAlias {
        scope: AccountAliasPermissionScope::Alias(
            iroha_data_model::alias_setup::ResolvedAccountAliasV1::new(
                "proved_counter@universal".parse()?,
                DataSpaceId::UNIVERSAL,
            ),
        ),
    };
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers();
    for permission in [
        Permission::from(CanManageSmartContractCode),
        Permission::from(CanEnactGovernance),
        Permission::from(alias_permission),
    ] {
        builder = builder
            .with_genesis_instruction(Grant::account_permission(permission, ALICE_ID.clone()));
    }
    let network = sandbox::start_network_async_or_skip(builder, TEST_NAME)
        .await?
        .ok_or_else(|| eyre!("required four-validator native network was skipped"))?;
    ensure!(
        network.peers().len() == 4,
        "expected exactly four validators"
    );
    network.ensure_blocks(1).await?;
    let client = bounded_client(&network.client());
    let http = reqwest::Client::builder()
        .timeout(integration_tests::http::request_timeout())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let artifact = counter_artifact();
    // The caller signs the gas budget; the artifact's trace bound derives none.
    ivm::ProgramMetadata::parse_for_profile(
        &artifact,
        ivm::IvmProfileId::declared(&artifact)
            .unwrap_or(ivm::IvmProfileId::of_policy(ivm::SyscallPolicy::AbiV1)),
    )?;
    let gas_limit = 20_000_000_u64;
    let fee_payment = FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(gas_limit));
    let (address, _, height) = deploy_contract_artifact(
        &client,
        &http,
        &artifact,
        "proved_counter",
        "deploy unavailable-relation counter",
    )
    .await?;
    network.ensure_blocks(height).await?;
    let intent = contract_probe_call_intent(&artifact, &address, &alias, "bump")?;
    // A supported ordinary call proves the deployed code, authority, fee path,
    // entrypoint and state readback work before testing unavailable admission.
    let ordinary = transaction(
        &client,
        Executable::ContractCall(intent.invocation),
        &intent.metadata,
        &fee_payment,
        1,
    )
    .await?;
    let hash = read_on_dedicated_thread({
        let client = client.clone();
        move || client.submit_transaction_and_wait(&ordinary)
    })
    .await?;
    applied_everywhere(&network, &http, hash, "ordinary counter call").await?;
    counter_everywhere(&network, &http, &address, "1").await?;
    let mut proposed = IvmProved {
        bytecode: IvmBytecode::from_compiled(artifact),
        overlay: Vec::<InstructionBox>::new().into(),
        events_commitment: Hash::new(b"unavailable execution events"),
        gas_policy_commitment: Hash::new(b"unavailable execution gas policy"),
    };
    rejected_unchanged_everywhere(
        &network,
        &http,
        &address,
        &intent.metadata,
        &fee_payment,
        &proposed,
        0,
        "empty claimed overlay",
    )
    .await?;
    proposed.overlay =
        vec![Log::new(Level::INFO, "unproved claimed effect".to_owned()).into()].into();
    proposed.events_commitment = Hash::new(b"different unproved events");
    proposed.gas_policy_commitment = Hash::new(b"different unproved gas policy");
    rejected_unchanged_everywhere(
        &network,
        &http,
        &address,
        &intent.metadata,
        &fee_payment,
        &proposed,
        1,
        "nonempty claimed overlay and different commitments",
    )
    .await?;
    Ok(())
}

#[test]
fn counter_fixture_uses_real_v1_interface_and_zk_mode() -> Result<()> {
    let artifact = counter_artifact();
    let parsed = ivm::ProgramMetadata::parse_for_profile(
        &artifact,
        ivm::IvmProfileId::declared(&artifact)
            .unwrap_or(ivm::IvmProfileId::of_policy(ivm::SyscallPolicy::AbiV1)),
    )?;
    ensure!(
        parsed.metadata.mode & ivm::ivm_mode::ZK != 0,
        "ZK mode missing"
    );
    let verified = ivm::verify_contract_artifact_with_declared_profile(&artifact)
        .map_err(|error| eyre!("{error}"))?;
    ensure!(
        verified
            .contract_interface
            .entrypoints
            .iter()
            .any(|entry| entry.name == "bump" && entry.params.is_empty()),
        "exact no-argument entrypoint missing"
    );
    Ok(())
}

#[test]
fn queue_refusal_requires_exact_http_status_and_single_header() {
    use reqwest::StatusCode;

    let response = |status: StatusCode, codes: &[&str], body: &'static str| {
        let mut response = iroha::http::Response::builder().status(status);
        for &code in codes {
            response = response.header("x-iroha-reject-code", code);
        }
        reqwest::Response::from(response.body(body).unwrap())
    };
    let exact = [PROVED_EXECUTION_UNAVAILABLE_CODE];
    require_queue_refusal(&response(StatusCode::BAD_REQUEST, &exact, "")).unwrap();

    // Body text can repeat the entire diagnostic of a different response.
    let misleading_body =
        "status: 400 Bad Request; reject code: PRTRY:PROVED_EXECUTION_UNAVAILABLE";
    for (status, codes) in [
        (StatusCode::ACCEPTED, exact.as_slice()),
        (StatusCode::SERVICE_UNAVAILABLE, &exact),
        (StatusCode::SERVICE_UNAVAILABLE, &[]),
        (StatusCode::BAD_REQUEST, &[]),
        (StatusCode::BAD_REQUEST, &["PRTRY:RUNTIME_REJECTED"]),
        (
            StatusCode::BAD_REQUEST,
            &["PRTRY:PROVED_EXECUTION_UNAVAILABLE_EXTRA"],
        ),
        (
            StatusCode::BAD_REQUEST,
            &[PROVED_EXECUTION_UNAVAILABLE_CODE; 2],
        ),
    ] {
        assert!(
            require_queue_refusal(&response(status, codes, misleading_body)).is_err(),
            "accepted {status} with reject-code headers {codes:?}"
        );
    }
}
