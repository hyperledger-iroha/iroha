//! Authenticate the receiver's remaining return allowance at a quiescent native tip.

use super::*;
use iroha::{
    client::{
        VerifiedPaymentReceipt, VerifiedPaymentReturn, canonical_network_request_signature_message,
        canonical_request_account_header_value, canonical_request_public_key_header_value,
        canonical_request_signature_header_value,
    },
    workflow::TransactionIdentityV1,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    ValidationFail,
    asset::AssetValue,
    block::consensus::SumeragiRootScope,
    executor::SettlementReplayDispositionV1,
    isi::{NativePaymentReturnLink, SettlementDetails, SettlementReceipt},
    sumeragi_finality::{VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1},
    transaction::{SignedTransaction, TransactionEntrypoint, error::TransactionRejectionReason},
};
use iroha_test_network::NetworkPeer;
use iroha_test_samples::ALICE_KEYPAIR;
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use std::sync::atomic::{AtomicU64, Ordering};

fn retry_cut_transport(error: &reqwest::Error, retried: bool) -> bool {
    !retried && (error.is_connect() || error.is_timeout())
}

#[tokio::test]
async fn cut_transport_retries_a_timeout_once_and_never_retries_a_malformed_request() {
    // Hold the loopback listener open without serving a response.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let timeout = client
        .get(format!("http://{}/", listener.local_addr().unwrap()))
        .timeout(Duration::from_millis(200))
        .send()
        .await
        .unwrap_err();
    assert!(timeout.is_timeout());
    assert!(retry_cut_transport(&timeout, false));
    assert!(!retry_cut_transport(&timeout, true));
    let malformed = client.get("invalid URL").build().unwrap_err();
    assert!(!retry_cut_transport(&malformed, false));
}

// Use the disposable network's existing ledger reader. Only this loopback test
// sends signed requests over HTTP. Neither payment party needs a ledger grant.
async fn read_cut(
    network: &Network,
    peer: &NetworkPeer,
    http: &reqwest::Client,
) -> Result<NativeResourceNamesStateV1> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let mut retried_transport = false;
    loop {
        let timestamp: u64 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let nonce = format!(
            "payment-allowance-{timestamp}-{}",
            NONCE.fetch_add(1, Ordering::Relaxed)
        );
        let challenge: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
        let challenge_hex = hex::encode(challenge);
        let url: reqwest::Url = format!(
            "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{challenge_hex}",
            peer.torii_url().trim_end_matches('/')
        )
        .parse()?;
        let message = canonical_network_request_signature_message(
            &network.network_id(),
            &reqwest::Method::GET,
            &url,
            &[],
            timestamp,
            &nonce,
        )?;
        let signature = iroha_crypto::Signature::new(ALICE_KEYPAIR.private_key(), &message);
        let response = http
            .get(url)
            .header("Accept", "application/x-norito")
            .header("X-Iroha-Finality-Challenge", challenge_hex)
            .header(
                "x-iroha-account",
                canonical_request_account_header_value(&ALICE_ID)?,
            )
            .header(
                "x-iroha-public-key",
                canonical_request_public_key_header_value(ALICE_KEYPAIR.public_key())?,
            )
            .header(
                "x-iroha-signature",
                canonical_request_signature_header_value(&signature)?,
            )
            .header("x-iroha-timestamp-ms", timestamp.to_string())
            .header("x-iroha-nonce", nonce)
            .timeout(Duration::from_secs(30))
            .send()
            .await;
        // Stay on this validator inside the caller's original 60-second budget.
        // Only a read without a response can get one fresh challenge. A bad
        // signature, a malformed body or a mismatched cut must still fail.
        let mut response = match response {
            Err(error) if retry_cut_transport(&error, retried_transport) => {
                retried_transport = true;
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            result => result?,
        };
        if matches!(
            response.status(),
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE
        ) {
            let delay = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(1);
            tokio::time::sleep(Duration::from_secs(delay.clamp(1, 60))).await;
            continue;
        }
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "signed World read failed with {}",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get_all(reqwest::header::CONTENT_TYPE)
                .iter()
                .map(|value| value.as_bytes())
                .eq([b"application/x-norito".as_slice()])
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes
                    .len()
                    .checked_add(chunk.len())
                    .is_some_and(|len| len <= NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1)
            );
            bytes.extend_from_slice(&chunk);
        }
        let cut = decode_unverified_native_resource_names_state_v1(&bytes)?;
        ensure!(
            cut.attestation.body.challenge == challenge
                && cut.attestation.body.network_id == network.network_id()
                && cut.attestation.body.node_id == peer.id(),
            "World read must bind the selected node, network and fresh challenge"
        );
        cut.attestation.verify(SumeragiRootScope::Global.into())?;
        return Ok(cut);
    }
}

/// Which side of the all-validator restart supplied these observations.
#[derive(Clone, Copy, Debug)]
pub(super) enum Phase {
    BeforeRestart,
    AfterRestart,
}

/// Only closed labels, verified quantities and public certificate, carrier or receipt hashes
/// can enter a successful observation. No endpoint, account, request or diagnostic
/// can be formatted here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    Payment,
    Rotated,
    Racing,
    Rejected,
    FullReturn,
    PartialReturn,
    Maximum,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ReceiptIdentity {
    pub transaction: HashOf<SignedTransaction>,
    pub receipt: HashOf<SettlementReceipt>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CheckedCut {
    pub case: Case,
    pub height: u64,
    pub context: Hash,
    pub payer_fees: u32,
    pub receiver_fees: u32,
    pub original: Option<ReceiptIdentity>,
    pub reverse: Option<ReceiptIdentity>,
    pub remaining: u32,
}

impl CheckedCut {
    fn line(self, phase: Phase, peer: usize) -> String {
        let source = if self.case == Case::Maximum {
            "finality_cold_replay"
        } else {
            "world"
        };
        let hashes = |value: Option<ReceiptIdentity>| {
            value.map_or_else(
                || ("none".to_owned(), "none".to_owned()),
                |id| (id.transaction.to_string(), id.receipt.to_string()),
            )
        };
        let (original, original_receipt) = hashes(self.original);
        let (reverse, reverse_receipt) = hashes(self.reverse);
        // A fully returned payment keeps an explicit zero. A rejection has no row.
        let remaining = self
            .original
            .map_or_else(|| "none".to_owned(), |_| self.remaining.to_string());
        let allowances = usize::from(self.original.is_some());
        let receipts = allowances + usize::from(self.reverse.is_some());
        format!(
            "native_payment_audit case={:?} phase={phase:?} peer={peer} source={source} \
             height={} context={} payer_principal={} receiver_principal={} principal_supply=1000000 \
             payer_fee={} receiver_fee={} sink_fee=100 fee_supply={} receipts={receipts} \
             original={original} reverse={reverse} original_receipt={original_receipt} \
             reverse_receipt={reverse_receipt} allowances={allowances} remaining={remaining}",
            self.case,
            self.height,
            self.context,
            1_000_000 - self.remaining,
            self.remaining,
            self.payer_fees,
            self.receiver_fees,
            self.payer_fees + 100 + self.receiver_fees,
        )
    }

    pub(super) fn report(self, phase: Phase, network: &Network) {
        // Emit only after every peer has authenticated this same cut. In particular
        // never emit a discarded H2 observation during an H2 -> H3 race.
        for index in 0..network.validators().len() {
            eprintln!("{}", self.line(phase, index));
        }
    }
}

#[test]
fn audit_lines_distinguish_absent_and_exhausted_limits_without_freeform_text() {
    let rejected = CheckedCut {
        case: Case::Rejected,
        height: 2,
        context: Hash::new(b"included rejection"),
        payer_fees: 99,
        receiver_fees: 0,
        original: None,
        reverse: None,
        remaining: 0,
    };
    let no_receipt = rejected.line(Phase::BeforeRestart, 0);
    assert!(no_receipt.contains("phase=BeforeRestart peer=0 source=world"));
    assert!(no_receipt.ends_with(
        "receipts=0 original=none reverse=none original_receipt=none reverse_receipt=none allowances=0 remaining=none"
    ));
    let original = ReceiptIdentity {
        transaction: HashOf::from_untyped_unchecked(Hash::new(b"original")),
        receipt: HashOf::from_untyped_unchecked(Hash::new(b"original receipt")),
    };
    let reverse = ReceiptIdentity {
        transaction: HashOf::from_untyped_unchecked(Hash::new(b"reverse")),
        receipt: HashOf::from_untyped_unchecked(Hash::new(b"reverse receipt")),
    };
    let full = CheckedCut {
        case: Case::FullReturn,
        height: 3,
        context: Hash::new(b"returned"),
        receiver_fees: 99,
        original: Some(original),
        reverse: Some(reverse),
        ..rejected
    };
    let exhausted = full.line(Phase::AfterRestart, 3);
    assert!(exhausted.contains("phase=AfterRestart peer=3 source=world"));
    assert!(exhausted.contains("fee_supply=298 receipts=2"));
    assert!(exhausted.contains(&format!(
        "original={} reverse={} original_receipt={} reverse_receipt={}",
        original.transaction, reverse.transaction, original.receipt, reverse.receipt
    )));
    assert!(exhausted.ends_with("allowances=1 remaining=0"));
    let maximum = CheckedCut {
        case: Case::Maximum,
        remaining: 250_000,
        payer_fees: 98,
        receiver_fees: 0,
        reverse: None,
        ..full
    }
    .line(Phase::AfterRestart, 1);
    assert!(maximum.contains("source=finality_cold_replay"));
    assert!(maximum.contains("payer_principal=750000 receiver_principal=250000"));
    assert!(maximum.contains(&format!(
        "original_receipt={} reverse_receipt=none",
        original.receipt
    )));
    assert!(maximum.ends_with("allowances=1 remaining=250000"));
    let rotated = CheckedCut {
        case: Case::Rotated,
        height: 3,
        original: Some(original),
        remaining: 250_000,
        ..rejected
    }
    .line(Phase::BeforeRestart, 2);
    assert!(rotated.contains("case=Rotated phase=BeforeRestart peer=2 source=world height=3"));
    assert!(rotated.contains("payer_fee=99 receiver_fee=0 sink_fee=100 fee_supply=199 receipts=1"));
    assert!(rotated.ends_with("allowances=1 remaining=250000"));
    for line in [no_receipt, exhausted, maximum, rotated] {
        assert!(line.starts_with("native_payment_audit "));
        assert!(
            line.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _=.-".contains(&b))
        );
    }
}

/// The exact controller replacement that preceded the original payment.
pub(super) struct Rotation {
    pub previous: AccountId,
    pub transaction: HashOf<SignedTransaction>,
}

/// The independently reviewed payment effects at the cut, including the authorized carriers.
#[derive(Clone, Copy)]
pub(super) enum Expected<'a> {
    Payment {
        original: &'a VerifiedPaymentReceipt,
        rotation: Option<&'a Rotation>,
    },
    BeforeReturn {
        original: &'a VerifiedPaymentReceipt,
        amount: u32,
    },
    Returned {
        linked: &'a VerifiedPaymentReturn,
        amount: u32,
    },
    Racing {
        original: &'a VerifiedPaymentReceipt,
        other: TransactionIdentityV1,
    },
    Rejected {
        request: &'a NativePaymentRequest,
        attempts: &'a [HashOf<SignedTransaction>],
    },
}

/// The recipient's authorized replacement consumed one fee at H2. The old
/// account must retain neither principal nor fees at the H3 payment cut.
fn check_rotation(
    first: &VerifiedSumeragiBlock,
    world: &VerifiedWorldStateSnapshotV1,
    rotation: &Rotation,
    original: &VerifiedPaymentReceipt,
) -> Result<()> {
    let manager = AccountId::new(key(0x77).public_key().clone());
    let payer = AccountId::new(key(0x76).public_key().clone());
    ensure!(first.height() == 2 && first.block().network_entrypoint_count() == 1);
    ensure!(matches!(
        first.block().network_entrypoint_at(0),
        Some(TransactionEntrypoint::External(signed))
            if signed.hash() == rotation.transaction && signed.authority() == &manager
    ));
    let replacement = rejected_payment::evidence(first.block(), 0)?;
    first.verify_committed_transaction(&original.network(), &replacement)?;
    ensure!(replacement.result().is_ok());
    let fee = replacement
        .result()
        .nexus_fee_receipt()
        .ok_or_else(|| eyre!("missing authenticated controller rotation fee"))?;
    ensure!(
        fee.block_height == 2
            && fee.fee_amount == Quantity::one()
            && fee.fee_asset_id == fee_asset()
            && fee.debit_source == FeeDebitSource::Account(manager)
            && fee.settlement == NexusFeeSettlementV1::Burn
            && fee.dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL
    );
    ensure!(original.settlement_id().owner() == &payer && original.settlement().authority == payer);
    world.verify_account_key_present(&payer)?;
    for definition in [principal(), fee_asset()] {
        world.verify_asset_absent(&AssetId::of(definition, rotation.previous.clone()))?;
    }
    Ok(())
}

/// A gateway may still have an unresolved carrier. If included, it must be the actual
/// second signature with an uncharged replay of the same H2 success.
fn check_race(
    first: &VerifiedSumeragiBlock,
    tip: &VerifiedSumeragiBlock,
    original: &VerifiedPaymentReceipt,
    other: TransactionIdentityV1,
) -> Result<()> {
    let mut original_seen = false;
    let mut retry_seen = false;
    for verified in std::iter::once(first).chain((tip.height() == 3).then_some(tip)) {
        let block = verified.block();
        ensure!(block.network_entrypoint_count() > 0);
        for (index, entrypoint) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(signed) = entrypoint else {
                return Err(eyre!("unexpected carrier in the gateway race"));
            };
            if signed.hash() == original.transaction_hash() {
                ensure!(!original_seen && verified.height() == 2);
                original_seen = true;
                continue;
            }
            ensure!(!retry_seen && signed.hash().as_ref() == &other.signed_transaction_hash);
            ensure!(Hash::from(signed.hash_as_entrypoint()).as_ref() == &other.entrypoint_hash);
            let evidence = rejected_payment::evidence(block, index.try_into()?)?;
            verified.verify_transaction_execution(&original.network(), &evidence)?;
            let result = evidence.result();
            let baseline = result
                .baseline()
                .ok_or_else(|| eyre!("expected a native retry"))?;
            ensure!(matches!(baseline.0.as_ref(),
                Err(TransactionRejectionReason::Validation(ValidationFail::SettlementReplay(replay)))
                    if replay.disposition == SettlementReplayDispositionV1::AlreadySettled
                        && &replay.settlement_id == original.settlement_id()
                        && replay.committed_block_height == 2
                        && replay.committed_block_hash == first.block().hash()
            ));
            ensure!(result.nexus_fee_receipt().is_none());
            retry_seen = true;
        }
    }
    ensure!(original_seen);
    Ok(())
}

/// Verify the complete receipt set. In this fixture the receiver starts with zero
/// principal, so their balance is exactly the remaining amount of the paid original.
fn check_receipts(
    expected: Expected<'_>,
    first: &VerifiedSumeragiBlock,
    tip: &VerifiedSumeragiBlock,
    world: &VerifiedWorldStateSnapshotV1,
    cut: &mut CheckedCut,
) -> Result<()> {
    const RECEIPTS: &str = "world.settlement_receipts";
    let (original, payment) = match expected {
        Expected::Rejected { request, attempts } => {
            // These are the hashes authenticated independently by authenticate_rejection.
            for (block, hash) in [first, tip].into_iter().zip(attempts) {
                let mut inputs = block.block().network_entrypoints();
                ensure!(
                    matches!(inputs.next(), Some(TransactionEntrypoint::External(signed))
                    if signed.hash() == *hash)
                );
                ensure!(inputs.next().is_none());
            }
            world.verify_table_keys_within::<SettlementId>(RECEIPTS, &[])?;
            world.verify_smart_contract_state_absent(&NativePaymentReturnLink::allowance_path(
                request.intent().intent_hash()?,
            ))?;
            return Ok(());
        }
        Expected::Racing { original, other } => {
            check_race(first, tip, original, other)?;
            (original, first)
        }
        Expected::Payment {
            original,
            rotation: Some(rotation),
        } => {
            check_rotation(first, world, rotation, original)?;
            ensure!(tip.height() == 3 && tip.block().network_entrypoint_count() == 1);
            (original, tip)
        }
        Expected::Returned { linked, .. } => (linked.original(), first),
        Expected::Payment {
            original,
            rotation: None,
        }
        | Expected::BeforeReturn { original, .. } => (original, first),
    };
    let mut ids = vec![original.settlement_id().clone()];
    ensure!(
        original.network() == payment.commitment().schedule.current.network_id
            && original.settlement().block_height == payment.height()
            && payment.context_id() == original.context_id()
    );
    payment.verify_committed_transaction(&original.network(), original.evidence())?;
    world.verify_table_value(RECEIPTS, original.settlement_id(), original.settlement())?;
    let SettlementDetails::Atomic(details) = &original.settlement().details else {
        return Err(eyre!("original payment must be atomic"));
    };
    ensure!(
        matches!(details.movements.as_slice(), [paid] if paid.quantity == Quantity::from(250_000_u32))
    );
    let mut remaining = 250_000_u32;
    if let Expected::Returned { linked, amount } = expected {
        let reverse = linked.reverse();
        ensure!(tip.context_id() == reverse.context_id());
        tip.verify_committed_transaction(&original.network(), reverse.evidence())?;
        world.verify_table_value(RECEIPTS, reverse.settlement_id(), reverse.settlement())?;
        ids.push(reverse.settlement_id().clone());
        cut.reverse = Some(ReceiptIdentity {
            transaction: reverse.transaction_hash(),
            receipt: HashOf::try_new(reverse.settlement())?,
        });
        let SettlementDetails::Atomic(returned) = &reverse.settlement().details else {
            return Err(eyre!("reverse payment must be atomic"));
        };
        ensure!(
            matches!(returned.movements.as_slice(), [leg] if leg.quantity == Quantity::from(amount))
        );
        world.verify_smart_contract_state_absent(&NativePaymentReturnLink::allowance_path(
            returned.intent_hash,
        ))?;
        remaining = remaining
            .checked_sub(amount)
            .ok_or_else(|| eyre!("excess return"))?;
    }
    world.verify_table_keys_within(RECEIPTS, &ids)?;
    world.verify_table_value(
        "world.smart_contract_state",
        &NativePaymentReturnLink::allowance_path(details.intent_hash),
        &norito::encode_canonical(&(original.transaction_hash(), Quantity::from(remaining)))?,
    )?;
    cut.original = Some(ReceiptIdentity {
        transaction: original.transaction_hash(),
        receipt: HashOf::try_new(original.settlement())?,
    });
    cut.remaining = remaining;
    Ok(())
}

/// Compare the exact native allowance preimage and balances against all four signed Worlds.
pub(super) async fn audit(network: &Network, phase: Phase, expected: Expected<'_>) -> Result<Hash> {
    ensure!(network.validators().len() == 4);
    let return_case = |amount| {
        if amount == 250_000 {
            Case::FullReturn
        } else {
            Case::PartialReturn
        }
    };
    let (case, mut height, payer_fees, receiver_fees) = match expected {
        Expected::Payment { rotation: None, .. } => (Case::Payment, 2, 99_u32, 0_u32),
        Expected::Payment {
            rotation: Some(_), ..
        } => (Case::Rotated, 3, 99, 0),
        Expected::Racing { .. } => (Case::Racing, 2, 99, 0),
        Expected::BeforeReturn { amount, .. } => (return_case(amount), 2, 99, 100),
        Expected::Returned { amount, .. } if (1..=250_000).contains(&amount) => {
            (return_case(amount), 3, 99, 99)
        }
        Expected::Rejected { attempts, .. } if (1..=2).contains(&attempts.len()) => (
            Case::Rejected,
            1 + u64::try_from(attempts.len())?,
            100 - u32::try_from(attempts.len())?,
            0,
        ),
        _ => return Err(eyre!("unexpected payment effects")),
    };
    let payer = AccountId::new(key(0x76).public_key().clone());
    let receiver = AccountId::new(key(0x77).public_key().clone());
    let (wire, trust) = pins(network)?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    'collect: loop {
        let mut agreed = None;
        for peer in network.validators() {
            let cut = tokio::time::timeout(Duration::from_secs(60), read_cut(network, peer, &http))
                .await??;
            let body = &cut.attestation.body;
            // If the second signed gateway carrier committed during collection, discard
            // every earlier cut and read all four at H3. This can advance only once.
            if matches!(expected, Expected::Racing { .. })
                && height == 2
                && body.status.committed_height == 3
            {
                height = 3;
                wait_for_applied_height(network, height).await?;
                continue 'collect;
            }
            ensure!(body.status.committed_height == height && body.status.applied_height == height);
            let mut trusted = verifier(&wire, &trust)?;
            trusted.verify(&body.genesis_finality_proof)?;
            let client = peer.client();
            let first = if height == 2 {
                trusted.verify(&body.finality_proof)?
            } else {
                let proof = client
                    .client()
                    .get_sumeragi_finality_proof_async(
                        NonZeroU64::new(2).unwrap(),
                        SumeragiRootScope::Global,
                    )
                    .await?;
                trusted.verify(&proof)?
            };
            let successor = (height == 3)
                .then(|| trusted.verify(&body.finality_proof))
                .transpose()?;
            ensure!(first.height() == 2);
            let tip = successor.as_ref().unwrap_or(&first);
            let world = cut.world_snapshot.authenticate(tip)?;
            ensure!(
                world.schema_hash()
                    == iroha_core::state::State::native_world_schema_hash_v1()
                        .map_err(|e| eyre!(e))?
            );
            let mut checked = CheckedCut {
                case,
                height,
                context: tip.context_id(),
                payer_fees,
                receiver_fees,
                original: None,
                reverse: None,
                remaining: 0,
            };
            check_receipts(expected, &first, tip, &world, &mut checked)?;
            let remaining = checked.remaining;
            world.verify_smart_contract_state_keys_complete(&cut.smart_contract_keys)?;
            let allowances = cut
                .smart_contract_keys
                .iter()
                .filter(|key| {
                    key.as_ref()
                        .starts_with(NativePaymentReturnLink::STATE_ROOT)
                })
                .count();
            ensure!(allowances == usize::from(!matches!(expected, Expected::Rejected { .. })));
            // The payer and sink start with 100 each. The receiver pays any
            // rotation or return fee. The payer funds each authorized rejection.
            for (definition, units) in [
                (fee_asset(), payer_fees + 100 + receiver_fees),
                (principal(), 1_000_000),
            ] {
                let supply = client
                    .account_client()
                    .query_single(FindAssetDefinitionById::new(definition.clone()))
                    .await?;
                world.verify_table_value("world.asset_definitions", &definition, &supply)?;
                ensure!(supply.total_quantity() == &Quantity::from(units));
            }
            for (asset, units) in [
                (
                    AssetId::of(principal(), payer.clone()),
                    1_000_000 - remaining,
                ),
                (AssetId::of(principal(), receiver.clone()), remaining),
                (AssetId::of(fee_asset(), payer.clone()), payer_fees),
                (AssetId::of(fee_asset(), receiver.clone()), receiver_fees),
                (AssetId::of(fee_asset(), ALICE_ID.clone()), 100),
            ] {
                if units == 0 {
                    world.verify_asset_absent(&asset)?;
                } else {
                    world.verify_table_value(
                        "world.assets",
                        &asset,
                        &AssetValue::new(Quantity::from(units)),
                    )?;
                }
            }
            ensure!(agreed.is_none_or(|prior| prior == checked));
            agreed = Some(checked);
        }
        let checked = agreed.ok_or_else(|| eyre!("no validator authenticated a payment cut"))?;
        checked.report(phase, network);
        return Ok(checked.context);
    }
}
