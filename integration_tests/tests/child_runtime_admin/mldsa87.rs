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
    let mut applied = None;
    for peer in network.validators() {
        let local = peer
            .client()
            .wait_for_transaction_applied_local(accepted, TransactionWaitOptions::default())?;
        let height = local
            .block_height
            .ok_or_else(|| eyre!("applied selected transaction has no block height"))?;
        ensure!(height > enrolled && applied.is_none_or(|expected| expected == height));
        applied = Some(height);
    }
    let applied = applied.ok_or_else(|| eyre!("no validator reported an applied receipt"))?;
    let after = signed_log(
        &client,
        definition,
        &key,
        "distinct transaction signed before revocation",
    )?;
    ensure!(after.hash_as_entrypoint() != authorized.hash_as_entrypoint());
    let revoked = submit(
        &client,
        SetMlDsa87TransactionKeyV1 {
            expected_generation: 1,
            key_digest: None,
        },
    )?;
    ensure!(revoked > applied);
    harness::await_height_on_every_peer(&network, revoked)?;
    ensure!(
        verify_authorization(&after, definition, |_| false)?
            .bindings()
            .count()
            == 1
    );
    let refusal = client
        .submit_transaction(&after)
        .expect_err("revoked authorization must be refused at admission");
    // The blocking client includes both the Torii header and decoded Norito envelope in its report.
    let report = refusal.to_string();
    ensure!(
        report.contains("; reject code: PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER;")
            && report.contains("PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER: failed to accept transaction: ML-DSA-87 signing member has no matching active enrollment"),
        "unexpected admission refusal: {report}"
    );
    verify_history(&network, revoked)?;
    Ok(())
}
