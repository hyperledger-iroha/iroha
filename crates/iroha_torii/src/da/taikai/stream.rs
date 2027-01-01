//! Permissionless stream opening via one successful fee-bearing transaction.
//! A hash in an SSM is a reference. Only a committed execution result proves payment.

use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};

use axum::http::StatusCode;
use iroha_core::{state::State, tx::external_entrypoint_hash_from_signed_hash};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::AccountId,
    block::{
        BlockHeader, consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES,
        execution_output::TransactionResultRef,
    },
    da::prelude::DaIngestRequest,
    taikai::TaikaiStreamBindingV1,
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_model_base::{metadata::Metadata, name::Name};

use super::{META_TAIKAI_EVENT_ID, META_TAIKAI_STREAM_ID, require_utf8};

type Failure = (StatusCode, String);
const TRANSACTION: &str = "taikai.stream_transaction";
const LANE: &str = "taikai.lane_id";
/// Rows and frames that the one read of an opening may visit. A chain allows far fewer
/// transactions in a block. The memory of the read has its own limit.
const MAX_WORK: u64 = 1 << 17;
/// Bytes that it may read, a few at a time. This is enough for the outputs of the largest
/// block and for the way to it, so no block can make its openings unusable.
const MAX_BYTES: u64 = 2 * MAX_EXECUTED_BLOCK_WIRE_BYTES;
/// Authenticated openings that a node remembers, if it serves fewer streams than this.
const MIN_REMEMBERED: usize = 1024;

/// Request-local witness, issued only for an opening that this node authenticated.
#[derive(Clone, Copy)]
pub(crate) struct PaidStream {
    pub(crate) binding: TaikaiStreamBindingV1,
    height: NonZeroUsize,
    /// Unix seconds at which the opening block was created.
    pub(crate) opened_secs: u64,
}

impl PaidStream {
    pub(crate) fn is_current(self, state: &State) -> bool {
        let input = external_entrypoint_hash_from_signed_hash(self.binding.transaction_hash);
        state.committed_entrypoint_height(&input) == Some(self.height)
    }
}

/// What one paid opening authorizes, taken from its committed transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Opening {
    height: NonZeroUsize,
    block: HashOf<BlockHeader>,
    opened_secs: u64,
    publisher: AccountId,
    /// Hashes of the names, because a name has no fixed size.
    event: Hash,
    stream: Hash,
    lane: u32,
}

impl Opening {
    fn new(
        height: NonZeroUsize,
        block: HashOf<BlockHeader>,
        opened_secs: u64,
        transaction: &SignedTransaction,
    ) -> Result<Self, Failure> {
        let metadata = transaction.metadata();
        let (event, stream, lane) = scope_of(metadata).ok_or_else(|| {
            forbidden("stream transaction does not name an event, a stream and a lane")
        })?;
        Ok(Self {
            height,
            block,
            opened_secs,
            publisher: transaction.authority().clone(),
            event,
            stream,
            lane,
        })
    }
}

/// The event, stream and lane that the metadata of an opening names.
fn scope_of(metadata: &Metadata) -> Option<(Hash, Hash, u32)> {
    let name = |key: &str| {
        let name: String = metadata.get(key)?.try_into_any().ok()?;
        name.parse::<Name>().ok()?;
        Some(Hash::new(name))
    };
    Some((
        name(META_TAIKAI_EVENT_ID)?,
        name(META_TAIKAI_STREAM_ID)?,
        metadata.get(LANE)?.try_into_any().ok()?,
    ))
}

#[derive(Default)]
struct Remembered {
    openings: BTreeMap<HashOf<SignedTransaction>, (u64, Opening)>,
    uses: u64,
}

/// Openings that this node has authenticated.
///
/// Reading one from the block history takes a share of the node's query memory, and a live
/// stream needs its opening for every fragment and every upload part. Each use compares the
/// opening with the committed chain again. Only the publisher of an opening can add it.
#[derive(Clone)]
pub(crate) struct Openings {
    remembered: Arc<parking_lot::Mutex<Remembered>>,
    limit: usize,
}

impl Openings {
    /// Remember enough openings for a node that serves at most `streams` streams.
    pub(crate) fn new(streams: usize) -> Self {
        Self {
            remembered: Arc::default(),
            limit: streams.max(MIN_REMEMBERED),
        }
    }

    fn get(
        &self,
        transaction: &HashOf<SignedTransaction>,
        height: NonZeroUsize,
        block: HashOf<BlockHeader>,
    ) -> Option<Opening> {
        let mut remembered = self.remembered.lock();
        remembered.uses += 1;
        let now = remembered.uses;
        let (used, opening) = remembered.openings.get_mut(transaction)?;
        if (opening.height, opening.block) != (height, block) {
            return None;
        }
        *used = now;
        Some(opening.clone())
    }

    fn insert(&self, transaction: HashOf<SignedTransaction>, opening: Opening) {
        let mut remembered = self.remembered.lock();
        remembered.uses += 1;
        let now = remembered.uses;
        remembered.openings.insert(transaction, (now, opening));
        while remembered.openings.len() > self.limit {
            let Some(oldest) = remembered
                .openings
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(transaction, _)| *transaction)
            else {
                return;
            };
            remembered.openings.remove(&oldest);
        }
    }

    /// Whether `transaction` is a remembered opening of `publisher`.
    pub(crate) fn contains(
        &self,
        transaction: &HashOf<SignedTransaction>,
        publisher: &AccountId,
    ) -> bool {
        self.remembered
            .lock()
            .openings
            .get(transaction)
            .is_some_and(|(_, opening)| opening.publisher == *publisher)
    }

    /// The other remembered openings of the publisher of `transaction`, with their replay
    /// windows.
    pub(crate) fn other_streams(
        &self,
        transaction: &HashOf<SignedTransaction>,
    ) -> Vec<(HashOf<SignedTransaction>, iroha_core::da::LaneEpoch)> {
        let remembered = self.remembered.lock();
        let Some((_, own)) = remembered.openings.get(transaction) else {
            return Vec::new();
        };
        remembered
            .openings
            .iter()
            .filter(|(other, (_, opening))| {
                *other != transaction && opening.publisher == own.publisher
            })
            .map(|(other, (_, opening))| {
                let window = iroha_core::da::LaneEpoch::new(
                    iroha_model_base::topology::LaneId::new(opening.lane),
                    TaikaiStreamBindingV1::new(*other).epoch(),
                );
                (*other, window)
            })
            .collect()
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

fn check_scope(request: &DaIngestRequest, opening: &Opening) -> Result<(), Failure> {
    let event = require_utf8(&request.metadata, META_TAIKAI_EVENT_ID)?;
    let stream = require_utf8(&request.metadata, META_TAIKAI_STREAM_ID)?;
    if opening.publisher != request.owner
        || opening.event != Hash::new(event)
        || opening.stream != Hash::new(stream)
        || opening.lane != request.lane_id.as_u32()
    {
        return Err(forbidden(
            "stream transaction does not authorize this publisher, event, stream and lane",
        ));
    }
    Ok(())
}

/// Whether this node has authenticated the opening that `request` names for its owner before.
/// This only orders waiting requests. [`authenticate`] decides about each of them.
pub(crate) fn is_known(openings: &Openings, request: &DaIngestRequest) -> bool {
    binding(request)
        .is_ok_and(|binding| openings.contains(&binding.transaction_hash, &request.owner))
}

pub(crate) fn authenticate(
    app: &crate::SharedAppState,
    request: &DaIngestRequest,
) -> Result<PaidStream, Failure> {
    let binding = binding(request)?;
    authenticate_payment(app, binding, |opening| check_scope(request, opening))
}

/// Staging has no media metadata yet. Require the same authority and lane
/// before writing even one part. Finish rechecks the complete signed request.
pub(crate) fn authenticate_upload(
    app: &crate::SharedAppState,
    owner: &AccountId,
    lane: iroha_model_base::topology::LaneId,
    epoch: u64,
    hash: HashOf<SignedTransaction>,
) -> Result<PaidStream, Failure> {
    let binding = TaikaiStreamBindingV1::new(hash);
    if binding.epoch() != epoch {
        return Err(forbidden(
            "upload partition differs from stream transaction",
        ));
    }
    authenticate_payment(app, binding, |opening| {
        if opening.publisher != *owner || opening.lane != lane.as_u32() {
            return Err(forbidden(
                "upload does not belong to this stream publisher and lane",
            ));
        }
        Ok(())
    })
}

fn unavailable() -> Failure {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "cannot authenticate stream transaction history".to_owned(),
    )
}

fn authenticate_payment(
    app: &crate::SharedAppState,
    binding: TaikaiStreamBindingV1,
    scope: impl FnOnce(&Opening) -> Result<(), Failure>,
) -> Result<PaidStream, Failure> {
    let transaction = binding.transaction_hash;
    let anchor = crate::canonical_transaction_anchor(&app.state, &transaction)
        .map_err(|_| unavailable())?
        // This node may only be behind the operator that already served the opening.
        .ok_or_else(|| {
            (
                StatusCode::TOO_EARLY,
                "stream transaction is not committed on this node yet".to_owned(),
            )
        })?;
    let known = app
        .taikai_openings
        .get(&transaction, anchor.height, anchor.block_hash);
    let opening = match &known {
        Some(opening) => opening.clone(),
        None => read_opening(app, binding, anchor.height, anchor.block_hash)?,
    };
    scope(&opening)?;
    let paid = PaidStream {
        binding,
        height: opening.height,
        opened_secs: opening.opened_secs,
    };
    if !paid.is_current(&app.state) {
        return Err(forbidden(
            "stream transaction changed during authentication",
        ));
    }
    if known.is_none() {
        app.taikai_openings.insert(transaction, opening);
    }
    Ok(paid)
}

/// Authenticate an opening in the committed history.
///
/// Only the opening itself is decoded. The other transactions of its block and the blocks
/// around it, which anyone can make large, do not count against this read.
fn read_opening(
    app: &crate::SharedAppState,
    binding: TaikaiStreamBindingV1,
    height: NonZeroUsize,
    block: HashOf<BlockHeader>,
) -> Result<Opening, Failure> {
    if height == NonZeroUsize::MIN {
        return Err(forbidden("a genesis transaction cannot open a stream"));
    }
    let owner = crate::history_producer::HistoryProducerOwner::authentication_read(app)
        .map_err(|_| unavailable())?;
    owner.scope(|| {
        let committed = app
            .state
            .read_committed_external_execution(
                height,
                binding.transaction_hash,
                MAX_WORK,
                MAX_BYTES,
                &owner.canonical_history_budget(),
            )
            .map_err(
                |error| match crate::canonical_history::committed_outcome_error(error) {
                    // No retry can change this, so the publisher must not wait for one.
                    crate::Error::HistoryReadExceedsBudget {
                        resource,
                        required,
                        limit,
                    } => (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!(
                            "the block of the stream transaction needs {required} {resource} to read and this node allows {limit}; open a new stream or use another operator"
                        ),
                    ),
                    _ => unavailable(),
                },
            )?
            .ok_or_else(|| {
                forbidden("stream transaction must have exactly one successful execution")
            })?;
        let height_u64 = u64::try_from(height.get()).map_err(|_| unavailable())?;
        check_payment(
            committed.transaction(),
            committed.result(),
            binding,
            height_u64,
        )?;
        Opening::new(
            height,
            block,
            committed.header().creation_time().as_secs(),
            committed.transaction(),
        )
    })
}

/// Validate the actual charge of the one committed execution of an opening.
fn check_payment(
    transaction: &SignedTransaction,
    result: TransactionResultRef<'_>,
    binding: TaikaiStreamBindingV1,
    height: u64,
) -> Result<(), Failure> {
    if transaction.hash() != binding.transaction_hash || result.is_err() {
        return Err(forbidden(
            "stream transaction must have exactly one successful execution",
        ));
    }
    let receipt = result
        .nexus_fee_receipt()
        .ok_or_else(|| forbidden("stream transaction has no paid network fee"))?;
    receipt
        .validate_for_network_input(
            &TransactionEntrypoint::External(transaction.clone()),
            height,
        )
        .map_err(|_| forbidden("stream transaction fee does not match the signed payment"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::da::prelude::{MetadataEntry, MetadataVisibility};
    use iroha_test_samples::BOB_ID;

    #[test]
    fn only_a_single_successful_paid_execution_opens_the_stream() {
        use iroha_crypto::{Algorithm, KeyPair};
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
        let check = |result: &TransactionResult, height| {
            check_payment(&tx, TransactionResultRef::Baseline(result), binding, height).is_ok()
        };
        let mut result = TransactionResult::new(Ok(Vec::new()));
        assert!(!check(&result, 42));
        let mut payload_only = receipt.clone();
        payload_only.schedule.tx_bytes_len =
            norito::canonical_frame_len(tx.payload()).unwrap() as u64;
        result.set_nexus_fee_receipt(Some(payload_only));
        assert!(!check(&result, 42));
        result.set_nexus_fee_receipt(Some(receipt.clone()));
        assert!(check(&result, 42));
        assert!(!check(&result, 41));
        let mut rejected = TransactionResult::new(Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "rejected".into(),
            },
        )));
        rejected.set_nexus_fee_receipt(Some(receipt.clone()));
        assert!(!check(&rejected, 42));
        let mut free = receipt;
        free.fee_amount = Quantity::zero();
        free.schedule.base_fee = Quantity::zero();
        result.set_nexus_fee_receipt(Some(free));
        assert!(!check(&result, 42));
    }

    /// A request and the metadata of the opening that authorizes it.
    fn scoped_request() -> (DaIngestRequest, Metadata) {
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
        metadata.insert(LANE.parse().unwrap(), request.lane_id.as_u32());
        (request, metadata)
    }

    fn opening(publisher: &AccountId, metadata: &Metadata) -> Option<Opening> {
        let (event, stream, lane) = scope_of(metadata)?;
        Some(Opening {
            height: NonZeroUsize::new(2).unwrap(),
            block: HashOf::from_untyped_unchecked(Hash::new(b"opening block")),
            opened_secs: 10,
            publisher: publisher.clone(),
            event,
            stream,
            lane,
        })
    }

    #[test]
    fn paid_stream_is_scoped_to_one_publisher_event_stream_and_lane() {
        let (request, metadata) = scoped_request();
        let paid = opening(&request.owner, &metadata).unwrap();
        check_scope(&request, &paid).unwrap();
        assert!(check_scope(&request, &opening(&BOB_ID, &metadata).unwrap()).is_err());
        for key in [META_TAIKAI_EVENT_ID, META_TAIKAI_STREAM_ID, LANE] {
            let mut wrong = metadata.clone();
            if key == LANE {
                wrong.insert(key.parse().unwrap(), request.lane_id.as_u32() + 1);
            } else {
                wrong.insert(key.parse().unwrap(), "other");
            }
            assert!(check_scope(&request, &opening(&request.owner, &wrong).unwrap()).is_err());
            // Text is not a lane, and a name cannot be empty or a number.
            wrong.insert(key.parse().unwrap(), "");
            assert!(scope_of(&wrong).is_none(), "{key}");
            wrong.remove(key);
            assert!(scope_of(&wrong).is_none(), "{key}");
        }
    }

    #[test]
    fn remembered_openings_are_bounded_and_bound_to_their_block() {
        let (request, metadata) = scoped_request();
        let opened = opening(&request.owner, &metadata).unwrap();
        let hash = |index: usize| {
            HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(index.to_le_bytes()))
        };
        let openings = Openings::new(1);
        assert_eq!(openings.limit, MIN_REMEMBERED);
        for index in 0..MIN_REMEMBERED {
            openings.insert(hash(index), opened.clone());
        }
        let find = |index: usize| openings.get(&hash(index), opened.height, opened.block);
        // The first one is in use, so the second one is the oldest.
        assert_eq!(find(0), Some(opened.clone()));
        openings.insert(hash(MIN_REMEMBERED), opened.clone());
        assert_eq!(find(1), None);
        for kept in [0, 2, MIN_REMEMBERED] {
            assert_eq!(find(kept), Some(opened.clone()), "{kept}");
        }
        let other = HashOf::from_untyped_unchecked(Hash::new(b"another block"));
        assert_eq!(openings.get(&hash(0), opened.height, other), None);
        assert_eq!(
            openings.get(&hash(0), NonZeroUsize::new(3).unwrap(), opened.block),
            None
        );
        // Streams of one account are counted for that account only.
        openings.insert(hash(5000), opening(&BOB_ID, &metadata).unwrap());
        assert!(openings.other_streams(&hash(5000)).is_empty());
        openings.insert(hash(5001), opening(&BOB_ID, &metadata).unwrap());
        assert_eq!(
            openings.other_streams(&hash(5001)),
            [(
                hash(5000),
                iroha_core::da::LaneEpoch::new(
                    request.lane_id,
                    TaikaiStreamBindingV1::new(hash(5000)).epoch()
                )
            )]
        );
        assert!(openings.other_streams(&hash(5002)).is_empty());
    }

    #[test]
    fn one_account_leaves_stream_windows_to_the_others() {
        use crate::da::{DaReceiptLog, ReplayCursorStore, custody::StreamWindow};
        use iroha_core::da::LaneEpoch;

        let (request, metadata) = scoped_request();
        let mut app = crate::mk_app_state_for_tests();
        // Paid streams get 18 of 24 windows, and one account gets four of them.
        let cursors = Arc::new(ReplayCursorStore::in_memory_with_max_lane_epochs(
            NonZeroUsize::new(24).unwrap(),
        ));
        let signer = app.da_receipt_signer.public_key().clone();
        Arc::get_mut(&mut app).unwrap().da_receipt_log =
            Arc::new(DaReceiptLog::in_memory(Arc::clone(&cursors), signer));
        let publish = |publisher: &AccountId, index: u64| {
            let binding = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(
                index.to_le_bytes(),
            )));
            let window = LaneEpoch::new(request.lane_id, binding.epoch());
            let opened = opening(publisher, &metadata).unwrap();
            let paid = PaidStream {
                binding,
                height: opened.height,
                opened_secs: opened.opened_secs,
            };
            app.taikai_openings.insert(binding.transaction_hash, opened);
            StreamWindow::new(&app, paid, window, 0).require_open(10)?;
            cursors.record(window, 0).unwrap();
            Ok::<_, Failure>(())
        };
        for index in 0..4 {
            publish(&request.owner, index).unwrap();
        }
        let (status, message) = publish(&request.owner, 4).unwrap_err();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            message.contains("already serves 4 streams of this account"),
            "{message}"
        );
        publish(&BOB_ID, 5).unwrap();
        // A stream that has its window goes on.
        publish(&request.owner, 0).unwrap();
    }

    /// Anyone can fill the block of an opening, or a block after it. The read must not
    /// depend on them, and a running stream must not need the node's query memory.
    #[test]
    fn an_opening_is_authenticated_beside_blocks_that_no_whole_read_can_hold() {
        use iroha_core::sumeragi::test_chain::{
            CertifiedTestChain,
            native_payment::{PaymentKind, fee_asset, payment_config},
        };
        use iroha_data_model::{
            Level,
            isi::Log,
            parameter::{Parameter, system::BlockParameters},
            transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
        };

        const LARGE: usize = 1_500_000;
        let mut config = payment_config(
            iroha_core::state::World::new(),
            PaymentKind::Applied,
            10,
            2_000,
        );
        // The default source policy proves only a few inputs per block. This network signs a
        // policy for a full block.
        let limits = BlockParameters::throughput_benchmark(512_u32.try_into().unwrap()).unwrap();
        config
            .genesis_parameters
            .extend(limits.parameters().map(Parameter::Block));
        let signer = config.genesis_key.clone();
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let (mut request, metadata) = scoped_request();
        request.owner = chain.genesis_account().clone();
        let network = chain.network_id();
        let owner = request.owner.clone();
        let sign = |created_ms: u64, metadata: &Metadata, text: usize| {
            let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, fee_asset(), 1_u32.into());
            let mut builder = TransactionBuilder::new(
                network,
                owner.clone(),
                FeePaymentIntent::authority(vec![limit], None),
            )
            .with_metadata(metadata.clone())
            .with_instructions([Log::new(Level::INFO, "x".repeat(text))]);
            builder.set_creation_time(std::time::Duration::from_millis(created_ms));
            builder.sign(signer.private_key())
        };
        let none = Metadata::default();
        // The opening shares its block with one large transaction and 505 small ones.
        let paid = sign(10_001, &metadata, 1);
        let second = sign(10_002, &metadata, 1);
        let unscoped = sign(10_003, &none, 1);
        let mut block = vec![
            sign(10_004, &none, LARGE),
            paid.clone(),
            second.clone(),
            unscoped.clone(),
        ];
        block.extend((0..505).map(|index| sign(10_005 + index, &none, 1)));
        let count = block.len();
        assert_eq!(chain.commit_at(20_000, block), vec![true; count]);
        // The next block is large as well, and the node restarts without its checkpoints.
        assert_eq!(
            chain.commit_at(30_000, vec![sign(20_001, &none, LARGE)]),
            [true]
        );
        chain.kura().clear_history_checkpoints_for_testing();

        let mut app = crate::mk_app_state_for_tests();
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.state = chain.state().clone();
            app.kura = chain.kura().clone();
        }
        let height = NonZeroUsize::new(2).unwrap();
        assert!(
            crate::read_pipeline_execution_carrier(&app, height).is_err(),
            "the fixture must exceed what a read of the whole block can hold"
        );
        let request_for = |transaction: &SignedTransaction| {
            let mut request = request.clone();
            let binding = TaikaiStreamBindingV1::new(transaction.hash());
            request.epoch = binding.epoch();
            request.metadata.items.push(MetadataEntry::new(
                TRANSACTION,
                binding.transaction_hash.to_string().into_bytes(),
                MetadataVisibility::Public,
            ));
            request
        };
        let status = |request: &DaIngestRequest| match authenticate(&app, request) {
            Ok(_) => StatusCode::OK,
            Err((status, _)) => status,
        };
        // Another account cannot use the opening, and it is not remembered for that account.
        let mut foreign = request_for(&paid);
        foreign.owner = BOB_ID.clone();
        assert_eq!(status(&foreign), StatusCode::FORBIDDEN);
        assert!(app.taikai_openings.remembered.lock().openings.is_empty());

        let opened = authenticate(&app, &request_for(&paid)).unwrap();
        assert_eq!(opened.height, height);
        assert_eq!(
            opened.opened_secs,
            chain
                .committed(2)
                .block()
                .header()
                .creation_time()
                .as_secs()
        );
        assert_eq!(status(&request_for(&unscoped)), StatusCode::FORBIDDEN);
        let unknown = sign(40_000, &metadata, 1);
        assert_eq!(status(&request_for(&unknown)), StatusCode::TOO_EARLY);

        // Public history reads hold all query memory. The running stream goes on, and an
        // opening that this node has not read yet is retried.
        let mut readers = Vec::new();
        while let Ok(reader) =
            crate::history_producer::HistoryProducerOwner::authentication_read(&app)
        {
            readers.push(reader);
        }
        assert!(!readers.is_empty());
        assert_eq!(status(&request_for(&paid)), StatusCode::OK);
        assert_eq!(status(&foreign), StatusCode::FORBIDDEN);
        assert_eq!(
            status(&request_for(&second)),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let upload = |owner: &AccountId, lane: u32| {
            authenticate_upload(
                &app,
                owner,
                iroha_model_base::topology::LaneId::new(lane),
                TaikaiStreamBindingV1::new(paid.hash()).epoch(),
                paid.hash(),
            )
            .map(|_| ())
            .map_err(|(status, _)| status)
        };
        let lane = request.lane_id.as_u32();
        assert_eq!(upload(&request.owner, lane), Ok(()));
        assert_eq!(upload(&BOB_ID, lane), Err(StatusCode::FORBIDDEN));
        assert_eq!(upload(&request.owner, lane + 1), Err(StatusCode::FORBIDDEN));
        drop(readers);
        assert_eq!(status(&request_for(&second)), StatusCode::OK);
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
