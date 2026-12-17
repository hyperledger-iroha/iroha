//! Permissionless stream opening via one successful fee-bearing transaction.
//! A hash in an SSM is a reference. Only a committed execution result proves payment.

use std::num::NonZeroUsize;

use axum::http::StatusCode;
use iroha_core::{state::State, tx::external_entrypoint_hash_from_signed_hash};
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId,
    block::execution_output::TransactionResultRef,
    da::prelude::DaIngestRequest,
    taikai::TaikaiStreamBindingV1,
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::json::Json;

use super::{META_TAIKAI_EVENT_ID, META_TAIKAI_STREAM_ID, require_utf8};

type Failure = (StatusCode, String);
const TRANSACTION: &str = "taikai.stream_transaction";

/// Request-local witness, issued only after checking the authenticated execution carrier.
#[derive(Clone, Copy)]
pub(crate) struct PaidStream {
    pub(crate) binding: TaikaiStreamBindingV1,
    height: NonZeroUsize,
}

impl PaidStream {
    pub(crate) fn is_current(self, state: &State) -> bool {
        let input = external_entrypoint_hash_from_signed_hash(self.binding.transaction_hash);
        state.committed_entrypoint_height(&input) == Some(self.height)
    }
}

fn forbidden(message: &str) -> Failure {
    (StatusCode::FORBIDDEN, message.to_owned())
}

fn binding(request: &DaIngestRequest) -> Result<TaikaiStreamBindingV1, Failure> {
    let hash = iroha_torii_shared::da::upload::DaUploadDescriptor::stream_for_request(request)
        .map_err(|reason| {
            (
                StatusCode::BAD_REQUEST,
                format!("invalid `{TRANSACTION}`: {reason}"),
            )
        })?
        .ok_or_else(|| forbidden("expected a Taikai segment"))?;
    let stream = TaikaiStreamBindingV1::new(hash);
    if request
        .metadata
        .items
        .iter()
        .any(|item| item.key == "da.registry.alias")
    {
        return Err(forbidden(
            "a stream transaction cannot register a global alias",
        ));
    }
    Ok(stream)
}

fn check_scope(
    request: &DaIngestRequest,
    authority: &AccountId,
    metadata: &Metadata,
) -> Result<(), Failure> {
    let event = require_utf8(&request.metadata, META_TAIKAI_EVENT_ID)?;
    let stream = require_utf8(&request.metadata, META_TAIKAI_STREAM_ID)?;
    if authority != &request.owner
        || metadata.get(META_TAIKAI_EVENT_ID) != Some(&Json::from(event))
        || metadata.get(META_TAIKAI_STREAM_ID) != Some(&Json::from(stream))
        || metadata.get("taikai.lane_id") != Some(&Json::from(request.lane_id.as_u32()))
    {
        return Err(forbidden(
            "stream transaction does not authorize this publisher, event, stream and lane",
        ));
    }
    Ok(())
}

pub(crate) fn authenticate(
    app: &crate::SharedAppState,
    request: &DaIngestRequest,
) -> Result<PaidStream, Failure> {
    let binding = binding(request)?;
    authenticate_payment(app, binding, |tx| {
        check_scope(request, tx.authority(), tx.metadata())
    })
}

/// Staging has no media metadata yet. Require the same authority and lane
/// before writing even one part. Finish rechecks the complete signed request.
pub(crate) fn authenticate_upload(
    app: &crate::SharedAppState,
    owner: &AccountId,
    lane: iroha_model_base::topology::LaneId,
    epoch: u64,
    hash: HashOf<SignedTransaction>,
) -> Result<(), Failure> {
    let binding = TaikaiStreamBindingV1::new(hash);
    if binding.epoch() != epoch {
        return Err(forbidden(
            "upload partition differs from stream transaction",
        ));
    }
    authenticate_payment(app, binding, |tx| {
        let metadata = tx.metadata();
        if tx.authority() != owner
            || metadata.get("taikai.lane_id") != Some(&Json::from(lane.as_u32()))
            || [META_TAIKAI_EVENT_ID, META_TAIKAI_STREAM_ID]
                .iter()
                .any(|key| {
                    metadata
                        .get(*key)
                        .and_then(|field| field.try_into_any::<iroha_model_base::name::Name>().ok())
                        .is_none()
                })
        {
            return Err(forbidden(
                "upload does not belong to this stream publisher and lane",
            ));
        }
        Ok(())
    })
    .map(|_| ())
}

fn authenticate_payment(
    app: &crate::SharedAppState,
    binding: TaikaiStreamBindingV1,
    scope: impl Fn(&SignedTransaction) -> Result<(), Failure>,
) -> Result<PaidStream, Failure> {
    let input = external_entrypoint_hash_from_signed_hash(binding.transaction_hash);
    let height = app
        .state
        .committed_entrypoint_height(&input)
        .ok_or_else(|| forbidden("stream transaction is not committed"))?;
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "cannot authenticate stream transaction history".to_owned(),
        )
    };
    let original =
        crate::read_pipeline_execution_carrier(app, height).map_err(|_| unavailable())?;
    original.owner.scope(|| {
        let calls = crate::canonical_history::signed_calls(original.carrier.block())
            .map_err(|_| unavailable())?;
        let tx = paid_transaction(
            calls,
            binding,
            u64::try_from(height.get()).map_err(|_| unavailable())?,
        )?;
        scope(tx)
    })?;
    let paid = PaidStream { binding, height };
    if !paid.is_current(&app.state) {
        return Err(forbidden(
            "stream transaction changed during authentication",
        ));
    }
    Ok(paid)
}

/// Select exactly one external execution and validate its actual charge.
/// Only callers with an authenticated block may issue a `PaidStream`.
fn paid_transaction<'a>(
    calls: impl Iterator<
        Item = (
            HashOf<TransactionEntrypoint>,
            &'a SignedTransaction,
            TransactionResultRef<'a>,
        ),
    >,
    binding: TaikaiStreamBindingV1,
    height: u64,
) -> Result<&'a SignedTransaction, Failure> {
    let input = external_entrypoint_hash_from_signed_hash(binding.transaction_hash);
    let mut matches = calls.filter(|(source, _, _)| *source == input);
    let (_, tx, result) = matches
        .next()
        .ok_or_else(|| forbidden("stream transaction was absent from its indexed block"))?;
    if tx.hash() != binding.transaction_hash || result.is_err() || matches.next().is_some() {
        return Err(forbidden(
            "stream transaction must have exactly one successful execution",
        ));
    }
    let receipt = result
        .nexus_fee_receipt()
        .ok_or_else(|| forbidden("stream transaction has no paid network fee"))?;
    receipt
        .validate_for_network_input(&TransactionEntrypoint::External(tx.clone()), height)
        .map_err(|_| forbidden("stream transaction fee does not match the signed payment"))?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::da::prelude::{MetadataEntry, MetadataVisibility};
    use iroha_test_samples::BOB_ID;

    #[test]
    fn only_a_single_successful_paid_execution_opens_the_stream() {
        use iroha_crypto::{Algorithm, Hash, KeyPair};
        use iroha_data_model::{
            block::consensus::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1},
            nexus::FeeDebitSource,
            transaction::{
                FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder,
                TransactionResult,
                error::{TransactionLimitError, TransactionRejectionReason},
                fee_metered_bytes,
            },
        };
        use iroha_primitives::numeric::Quantity;

        let key = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
        let authority = AccountId::new(key.public_key().clone());
        let asset: iroha_data_model::asset::AssetDefinitionId =
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, asset.clone(), 1_u32.into());
        let mut builder = TransactionBuilder::new(
            crate::signed_query_test_network_id(),
            authority.clone(),
            FeePaymentIntent::authority(vec![limit], None),
        );
        builder.set_creation_time(std::time::Duration::from_millis(123));
        let tx = builder.sign(key.private_key());
        let binding = TaikaiStreamBindingV1::new(tx.hash());
        let source = TransactionEntrypoint::External(tx.clone()).hash();
        let receipt = NexusFeeReceipt {
            version: NexusFeeReceipt::VERSION,
            source_id: *Hash::from(source).as_ref(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(0),
            lane_id: iroha_model_base::topology::LaneId::SINGLE,
            block_height: 42,
            debit_source: FeeDebitSource::Account(authority),
            fee_asset_id: asset,
            program_revision: None,
            lease_id: None,
            fee_amount: 1_u32.into(),
            settlement: NexusFeeSettlementV1::Burn,
            schedule: NexusFeeScheduleInputs {
                tx_bytes_len: fee_metered_bytes(&tx).unwrap() as u64,
                instruction_count: 0,
                gas_used: 0,
                base_fee: 1_u32.into(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: Quantity::zero(),
                per_gas_unit_fee: Quantity::zero(),
            },
        };
        let check = |result: &TransactionResult, height, copies| {
            let call = (source, &tx, TransactionResultRef::Baseline(result));
            paid_transaction(std::iter::repeat_n(call, copies), binding, height).is_ok()
        };
        let mut result = TransactionResult::new(Ok(Vec::new()));
        assert!(!check(&result, 42, 1));
        let mut payload_only = receipt.clone();
        payload_only.schedule.tx_bytes_len =
            norito::canonical_frame_len(tx.payload()).unwrap() as u64;
        result.set_nexus_fee_receipt(Some(payload_only));
        assert!(!check(&result, 42, 1));
        result.set_nexus_fee_receipt(Some(receipt.clone()));
        assert!(check(&result, 42, 1));
        assert!(!check(&result, 41, 1));
        assert!(!check(&result, 42, 0));
        assert!(!check(&result, 42, 2));
        let mut rejected = TransactionResult::new(Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "rejected".into(),
            },
        )));
        rejected.set_nexus_fee_receipt(Some(receipt.clone()));
        assert!(!check(&rejected, 42, 1));
        let mut free = receipt;
        free.fee_amount = Quantity::zero();
        free.schedule.base_fee = Quantity::zero();
        result.set_nexus_fee_receipt(Some(free));
        assert!(!check(&result, 42, 1));
    }

    #[test]
    fn paid_stream_is_scoped_to_one_publisher_event_stream_and_lane() {
        let mut request = crate::da::ingest::tests::sample_request();
        let mut metadata = Metadata::default();
        for (field, value) in [
            (META_TAIKAI_EVENT_ID, "live"),
            (META_TAIKAI_STREAM_ID, "main"),
        ] {
            metadata.insert(field.parse().unwrap(), value);
            request.metadata.items.push(MetadataEntry::new(
                field,
                value.as_bytes().to_vec(),
                MetadataVisibility::Public,
            ));
        }
        metadata.insert("taikai.lane_id".parse().unwrap(), request.lane_id.as_u32());
        check_scope(&request, &request.owner, &metadata).unwrap();
        assert!(check_scope(&request, &BOB_ID, &metadata).is_err());
        for key in [
            META_TAIKAI_EVENT_ID,
            META_TAIKAI_STREAM_ID,
            "taikai.lane_id",
        ] {
            let mut wrong = metadata.clone();
            wrong.insert(key.parse().unwrap(), "other");
            assert!(check_scope(&request, &request.owner, &wrong).is_err());
        }
    }

    #[test]
    fn stream_partition_is_derived_and_cannot_grant_an_alias() {
        let mut request = crate::da::ingest::tests::sample_request();
        let stream = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"stream"),
        ));
        assert!(binding(&request).is_err());
        request.metadata.items.push(MetadataEntry::new(
            TRANSACTION,
            stream.transaction_hash.to_string().into_bytes(),
            MetadataVisibility::Public,
        ));
        assert!(binding(&request).is_err());
        request.epoch = stream.epoch();
        assert_eq!(binding(&request).unwrap(), stream);
        request.metadata.items.push(MetadataEntry::new(
            "da.registry.alias",
            b"foreign".to_vec(),
            MetadataVisibility::Public,
        ));
        assert!(binding(&request).is_err());
    }
}
