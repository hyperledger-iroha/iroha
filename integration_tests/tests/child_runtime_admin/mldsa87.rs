//! A funded original controller enrolls, uses and revokes a governed signing key on four validators.

use super::*;
use iroha::client::{AccountTransactionDraft, FeeQuoteRequest};
use iroha_crypto::mldsa87 as crypto;
use iroha_data_model::{
    isi::mldsa87_transaction_key::SetMlDsa87TransactionKeyV1,
    runtime::{definition::DefinitionId, lifecycle::SelectionTransitionV1},
    transaction::{
        SignedTransaction, TransactionBuilder,
        mldsa87::{SigningMember, public_key_digest, verify_authorization},
    },
};
use iroha_test_network::NetworkPeer;
use iroha_torii_shared::{ErrorEnvelope, route_catalog::pipeline};
use iroha_version::codec::DecodeVersioned as _;

fn activate(network: &Network, client: &Client) -> Result<DefinitionId> {
    let module = "iroha.transaction.mldsa87.v1";
    let admins = policy();
    let complete = draft_addition(network, module, harness::tip(client)? + 12, 0x87)?;
    let nonce = publish_descriptors(network, client, &admins, &complete)?;
    let change = draft_addition(network, module, harness::tip(client)? + 12, 0x87)?;
    ensure!(
        change.publish.is_empty()
            && change.predecessor == complete.predecessor
            && change.successor == complete.successor
            && change.transitions == complete.transitions,
        "publication changed the selected ML-DSA-87 upgrade"
    );
    let mut bindings = change
        .transitions
        .iter()
        .filter_map(|transition| match transition {
            SelectionTransitionV1::Bind(binding)
                if binding.wire_id == SetMlDsa87TransactionKeyV1::WIRE_ID =>
            {
                Some(binding.implementation)
            }
            _ => None,
        });
    let definition = bindings
        .next()
        .ok_or_else(|| eyre!("draft lacks the enrollment binding"))?;
    ensure!(bindings.next().is_none(), "duplicate enrollment binding");
    let id = change.id()?;
    let scheduled = submit(
        client,
        certificate(
            network,
            &admins,
            nonce,
            ChildRuntimeAdminActionV1::Schedule {
                change_set: change.clone(),
                provenance: Vec::new(),
            },
            usize::from(admins.threshold),
        )?,
    )?;
    harness::await_height_on_every_peer(network, scheduled)?;
    let validators = network.validators().len();
    support(network, client, id, change.predecessor, validators)?;
    carry(network, client, change.effective_height)?;
    assert_record(
        network,
        id,
        ChangeSetStatusV1::Activated(change.effective_height),
        change.successor,
        validators,
    )?;
    Ok(definition)
}

fn signed_log(
    client: &Client,
    definition: DefinitionId,
    key: &crypto::KeyPair,
    label: &str,
) -> Result<SignedTransaction> {
    let account = client.account_client();
    let payload = account.prepare_transaction(AccountTransactionDraft::new(
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            label.to_owned(),
        ))],
        fee(),
        Default::default(),
    ))?;
    let builder = TransactionBuilder::from_payload(payload)?.with_mldsa87_definition(definition)?;
    let quote = client.quote_fees(FeeQuoteRequest::AccountSignature {
        payload: builder.payload(),
    })?;
    ensure!(
        builder
            .payload()
            .fee_payment_intent()
            .has_same_payer_and_gas_bound(&quote.intent)
    );
    let signed = builder
        .with_fee_payment_intent(quote.intent)
        .sign_with_mldsa87_definition(
            definition,
            &[SigningMember::MlDsa87 {
                signer: account
                    .authority()
                    .try_signatory()
                    .ok_or_else(|| eyre!("expected single original controller"))?,
                generation: NonZeroU64::MIN,
                key,
            }],
        )?;
    let encoded = signed.encode_wire_v1()?;
    let external = SignedTransaction::decode_all_versioned(&encoded)?;
    ensure!(external == signed && external.encode_wire_v1()? == encoded);
    Ok(external)
}

fn applied_height_on_every_validator(
    network: &Network,
    hash: HashOf<SignedTransaction>,
) -> Result<u64> {
    let mut applied = None;
    for peer in network.validators() {
        let local = peer
            .client()
            .wait_for_transaction_applied_local(hash, TransactionWaitOptions::default())?;
        let height = local
            .block_height
            .ok_or_else(|| eyre!("applied transaction has no block height"))?;
        ensure!(applied.is_none_or(|expected| expected == height));
        applied = Some(height);
    }
    applied.ok_or_else(|| eyre!("no validator reported an applied receipt"))
}

async fn assert_signature_refusal(
    peer: &NetworkPeer,
    transaction: &SignedTransaction,
    expected: &str,
) -> Result<()> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HEIGHT_TIMEOUT)
        .build()?
        .post(format!(
            "{}{}",
            peer.torii_url(),
            pipeline::TRANSACTION.path()
        ))
        .header("content-type", "application/x-norito")
        .header("accept", "application/x-norito")
        .body(transaction.encode_wire_v1()?)
        .send()
        .await?;
    ensure!(response.status() == reqwest::StatusCode::BAD_REQUEST);
    let mut reject_codes = response.headers().get_all("x-iroha-reject-code").iter();
    ensure!(
        reject_codes.next().is_some_and(|code| code == expected) && reject_codes.next().is_none()
    );
    let envelope: ErrorEnvelope = norito::decode_canonical(&response.bytes().await?)?;
    // The public envelope keeps the protocol-specific cause in details.reject_code.
    ensure!(envelope.code() == "bad_request");
    ensure!(
        envelope
            .details
            .as_ref()
            .and_then(|d| d.reject_code.as_deref())
            == Some(expected)
    );
    Ok(())
}

#[test]
fn four_validators_apply_enrolled_signature_and_refuse_it_after_revocation() -> Result<()> {
    let Some((network, runtime)) =
        sandbox::start_network_blocking_or_skip(builder()?, "selected-mldsa87-authorization")?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4);
    let client = network.client();
    let definition = activate(&network, &client)?;
    let key = crypto::KeyPair::from_seed(b"selected ML-DSA-87 network signing fixture")?;
    let enrolled = submit(
        &client,
        SetMlDsa87TransactionKeyV1 {
            expected_generation: 0,
            key_digest: Some(public_key_digest(key.public_key())),
        },
    )?;
    harness::await_height_on_every_peer(&network, enrolled)?;
    let authorized = signed_log(&client, definition, &key, "selected transaction authorized")?;
    let accepted = client.submit_transaction(&authorized)?;
    ensure!(accepted == authorized.hash());
    let applied = applied_height_on_every_validator(&network, accepted)?;
    ensure!(applied > enrolled);
    let after = signed_log(
        &client,
        definition,
        &key,
        "distinct transaction signed before revocation",
    )?;
    ensure!(after.hash_as_entrypoint() != authorized.hash_as_entrypoint());
    let revoke = client.submit(
        SetMlDsa87TransactionKeyV1 {
            expected_generation: 1,
            key_digest: None,
        },
        fee(),
    )?;
    let revoked = applied_height_on_every_validator(&network, revoke)?;
    ensure!(revoked > applied);

    let verified = verify_authorization(&after, definition, |_| false)?;
    let mut bindings = verified.bindings();
    let binding = bindings
        .next()
        .ok_or_else(|| eyre!("missing verified signing member"))?;
    ensure!(bindings.next().is_none());
    ensure!(Some(binding.signer) == client.account_client().authority().try_signatory());
    ensure!(binding.generation == NonZeroU64::MIN && binding.public_key == key.public_key());

    // The valid generation-one proof belongs to the original member, whose applied
    // revocation advanced enrollment to generation two without an active key.
    let peer = &network.validators()[0];
    runtime.block_on(assert_signature_refusal(
        peer,
        &after,
        "PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER",
    ))?;
    // A genuine proof over the other payload must fail cryptography before enrollment.
    let wrong_payload = TransactionBuilder::from_payload(after.payload().clone())?
        .build_with_signature(authorized.signature().payload().clone());
    runtime.block_on(assert_signature_refusal(
        peer,
        &wrong_payload,
        "PRTRY:TX_SIGNATURE_INVALID",
    ))?;
    verify_history(&network, revoked)?;
    Ok(())
}
