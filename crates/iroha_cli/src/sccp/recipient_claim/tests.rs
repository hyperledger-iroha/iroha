//! Recipient bundles exercise native verification and exact unsigned instruction ordering.

use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::sccp::light_client::{
    SccpLcAdvanceBytesV1, SccpLcBootstrapV1, SccpLightClientParamsV1,
};
use iroha_sccp::{
    ethereum_source::EthereumLogV1,
    light_client::{
        self,
        ethereum::{
            EthereumAncestryV1, EthereumEventSelectorV1, EthereumLogRangeV1, EthereumLogRefV1,
            EthereumProofAnchorV1, EthereumSourceProofV1,
        },
        profile::GENESIS_PROFILES,
        proof::SccpSourceProofV1,
    },
    test_support::ethereum::{
        SyntheticBeaconChainV1, SyntheticBlockFieldsV1, execution_header_rlp, execution_of,
        receipt_root_and_proof, successful_receipt, transfer_log, voided_log,
    },
    v1::evm_abi::TransferToTairaLogV1,
};
use iroha_sccp_rpc::SourceSelection;
use std::cell::Cell;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;
const PERIOD: u64 = 1_868;
/// How a source answers a request for an advance.
#[derive(Clone, Copy)]
enum Serves {
    Whole,
    /// It fails before the advance is whole.
    Midway,
    /// It has nothing newer.
    Behind,
}
struct Source {
    advance: SccpLcAdvanceBytesV1,
    /// The newest set of a light client that `advance` goes on from.
    from: u64,
    evidence: SourceEvidenceV1,
    /// The set without which there is no evidence.
    needs: u64,
    /// How many of the next requests for evidence fail whatever the light client stores.
    failures: Cell<usize>,
    selected: Cell<usize>,
    serves: Cell<[Serves; 2]>,
}
impl SourceSelection for Source {
    fn selections(&self) -> usize {
        2
    }
    fn selection(&self) -> usize {
        self.selected.get() % self.selections()
    }
    fn select(&self, index: usize) {
        self.selected.set(index);
    }
}
impl SourceChainBuilder for Source {
    fn network(&self) -> SccpNetworkV1 {
        NETWORK
    }
    fn bootstrap(&self) -> std::result::Result<SccpLcBootstrapV1, BuildError> {
        Err(BuildError::Unavailable(
            "bootstrap is not part of a claim".into(),
        ))
    }
    fn advance(
        &self,
        light_client: &dyn TairaLightClientView,
        budget: AdvanceBudgetV1,
    ) -> std::result::Result<SccpLcAdvanceBytesV1, BuildError> {
        if light_client.light_client()?.head.latest_set_id != self.from
            || self.advance.as_bytes().len() > budget.max_bytes
        {
            return Err(BuildError::UpToDate("outside this source range".into()));
        }
        match self.serves.get()[self.selection()] {
            Serves::Behind => Err(BuildError::UpToDate("an older head".into())),
            Serves::Midway if !budget.partial => {
                Err(BuildError::NotServed("the second step".into()))
            }
            Serves::Whole | Serves::Midway => Ok(self.advance.clone()),
        }
    }
    fn evidence(
        &self,
        _: &SourceEventRefV1,
        view: &dyn TairaLightClientView,
        _: u64,
    ) -> std::result::Result<SourceEvidenceV1, BuildError> {
        if let Some(left) = self.failures.get().checked_sub(1) {
            self.failures.set(left);
            return Err(BuildError::NotServed("anything for a moment".into()));
        }
        if view.light_client()?.head.latest_set_id < self.needs {
            // The last source asked fails for another reason than the light client's age.
            return Err(if self.selection() == 0 {
                BuildError::NotServed("a proof under a stored signer".into())
            } else {
                BuildError::Json("the block is pruned".into())
            });
        }
        Ok(self.evidence.clone())
    }
}
/// A light client and the proof of `selector` in a receipt with `log`, whose block lies in the
/// next period.
fn recorded(
    log: EthereumLogV1,
    selector: EthereumEventSelectorV1,
) -> (LightClientReplayV1, Source, u64) {
    let beacon = SyntheticBeaconChainV1::mainnet();
    let slot = (PERIOD + 1) * 8_192;
    let now = beacon.slot_unix_ms(slot + 300);
    let initial = light_client::verify_bootstrap_with_profiles(
        &GENESIS_PROFILES,
        NETWORK,
        &SccpLightClientParamsV1::defaults_for(NETWORK).unwrap(),
        &beacon.bootstrap_with_execution(
            PERIOD * 8_192 + 64,
            &beacon.synthetic_execution(PERIOD * 8_192 + 64),
        ),
        now,
    )
    .unwrap();
    let (receipts_root, receipt_proof) =
        receipt_root_and_proof(&[successful_receipt(vec![log])], 0);
    let header = execution_header_rlp(&SyntheticBlockFieldsV1 {
        parent_hash: [0x11; 32],
        number: 1_000,
        timestamp: beacon.slot_unix_ms(slot + 150) / 1_000,
        state_root: [0x22; 32],
        receipts_root,
    });
    let proof = SccpSourceProofV1::Ethereum(EthereumSourceProofV1 {
        anchor: EthereumProofAnchorV1::FinalityUpdate(Box::new(
            beacon.finality_update_for(execution_of(&header), slot + 200),
        )),
        ancestry: EthereumAncestryV1::SameBlock,
        event_header: header,
        transaction_index: 0,
        receipt_proof,
        event: selector,
    })
    .to_bytes()
    .unwrap();
    (
        LightClientReplayV1::installed(&GENESIS_PROFILES, NETWORK, &initial),
        Source {
            advance: beacon
                .catch_up_advance(PERIOD, PERIOD + 1)
                .to_bytes()
                .unwrap(),
            from: PERIOD,
            evidence: SourceEvidenceV1 {
                backfills: Vec::new(),
                proof,
            },
            needs: PERIOD + 1,
            failures: Cell::new(0),
            selected: Cell::new(0),
            serves: Cell::new([Serves::Whole; 2]),
        },
        now,
    )
}
fn fixture() -> (AccountId, Vec<u8>, LightClientReplayV1, Source, u64) {
    let key = KeyPair::from_seed(vec![0x58; 32], Algorithm::Ed25519);
    let authority = AccountId::new(key.public_key().clone());
    let payload = SccpTransferPayloadV1::inbound(
        NETWORK,
        7,
        1,
        10_000_100,
        vec![0x55; 20],
        AccountAddress::from_account_id(&authority)
            .unwrap()
            .canonical_bytes()
            .unwrap(),
    )
    .unwrap()
    .encode()
    .unwrap();
    let log = transfer_log(
        [0x33; 20],
        &TransferToTairaLogV1 {
            message_id: [0x47; 32],
            sender: [0x55; 20],
            nonce: 7,
            payload: payload.clone(),
        },
    );
    let selector = EthereumEventSelectorV1::TransferToTaira(EthereumLogRefV1 { log_index: 0 });
    let (original, source, now) = recorded(log, selector);
    (authority, payload, original, source, now)
}
fn event() -> SourceEventRefV1 {
    SourceEventRefV1::Evm {
        tx_hash: [0x71; 32],
        event: iroha_sccp_rpc::builders::ethereum::EthereumEventV1::TransferToTaira {
            log_index: 0,
        },
    }
}

#[test]
fn recipient_bundle_verifies_dependent_proof_without_changing_original_state() {
    let (authority, payload, original, source, now) = fixture();
    let before = original.light_client().unwrap();
    assert!(
        build(
            &original,
            original.clone(),
            &source,
            Wanted::Burn(&event(), &payload),
            CatchUp::Never,
            now
        )
        .is_err()
    );
    source.select(0);
    let evidence = build(
        &original,
        original.clone(),
        &source,
        Wanted::Burn(&event(), &payload),
        CatchUp::Bundled(1),
        now,
    )
    .unwrap();
    assert_eq!(evidence.advances.len(), 1);
    assert_eq!(
        evidence.advances[0].expected_state_hash,
        Some(before.state_hash)
    );
    assert_eq!(original.light_client().unwrap(), before);
    let bytes = source.advance.clone();
    let proof = source.evidence.proof.clone();
    let instructions =
        instructions(&authority, true, NETWORK, 1, payload.clone(), evidence).unwrap();
    assert_eq!(instructions.len(), 3);
    let iroha_data_model::isi::RegisterBox::Account(register) = instructions[0]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::RegisterBox>()
        .unwrap()
    else {
        panic!("the first instruction must register only the original recipient");
    };
    assert_eq!(register.object, Account::new(authority.clone()));
    let advance = instructions[1]
        .as_any()
        .downcast_ref::<AdvanceSccpLightClientV1>()
        .unwrap();
    assert_eq!(advance.advance, bytes);
    assert_eq!(advance.expected_state_hash, Some(before.state_hash));
    let submit = instructions[2]
        .as_any()
        .downcast_ref::<SubmitSccpInboundMessageV1>()
        .unwrap();
    assert_eq!(submit.proof, proof);
    assert_eq!(submit.payload, payload);
    require_recipient(&authority, &payload, 10_000_000).unwrap();
    assert!(require_recipient(&authority, &payload, 10_000_100).is_err());
    let other = AccountId::new(
        KeyPair::from_seed(vec![0x59; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    assert!(require_recipient(&other, &payload, 0).is_err());
    let multisig = AccountId::new_multisig(
        iroha_data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha_data_model::account::MultisigMember::new(
                    KeyPair::from_seed(vec![0x5a; 32], Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                    1,
                )
                .unwrap(),
            ],
        )
        .unwrap(),
    );
    assert_eq!(
        require_recipient(&multisig, &payload, 0)
            .unwrap_err()
            .to_string(),
        "a multisig recipient cannot self-claim"
    );
}

/// What a claim that is no bundle finds for the burn when Taira stores `stored`.
fn plain(
    stored: &LightClientReplayV1,
    source: &Source,
    payload: &[u8],
    now: u64,
) -> Result<Evidence> {
    source.select(0);
    build(
        stored,
        stored.clone(),
        source,
        Wanted::Burn(&event(), payload),
        CatchUp::Separate,
        now,
    )
}

#[test]
fn of_two_claims_at_the_same_moment_the_second_advance_changes_nothing() {
    let (_, payload, mut stored, source, now) = fixture();
    let first = plain(&stored, &source, &payload, now).unwrap();
    let second = plain(&stored, &source, &payload, now).unwrap();
    for evidence in [&first, &second] {
        assert_eq!(evidence.advances.len(), 1);
        assert_eq!(evidence.advances[0].network, NETWORK);
        // With an expected state the second one would fail.
        assert_eq!(evidence.advances[0].expected_state_hash, None);
    }
    let brings_nothing = |stored: &LightClientReplayV1| {
        catch_up::brings_nothing(stored, &second.advances[0].advance, now)
    };
    assert!(!brings_nothing(&stored));
    let delta = stored.advance(&first.advances[0].advance, now).unwrap();
    assert!(delta.moves_head() && !delta.new_sets.is_empty());
    let after = stored.light_client().unwrap();

    assert!(
        brings_nothing(&stored),
        "the second step ends as superseded"
    );
    let delta = stored.advance(&second.advances[0].advance, now).unwrap();
    assert!(!delta.moves_head() && delta.new_sets.is_empty());
    assert_eq!(stored.light_client().unwrap(), after);

    // Both claims go on, and neither needs another advance.
    assert!(
        plain(&stored, &source, &payload, now)
            .unwrap()
            .advances
            .is_empty()
    );
}

#[test]
fn a_claim_that_one_advance_does_not_help_sends_nothing_and_names_the_command() {
    let (_, payload, stored, mut source, now) = fixture();
    source.needs = PERIOD + 2;
    let Err(error) = plain(&stored, &source, &payload, now) else {
        panic!("one advance is not enough");
    };
    let error = error.to_string();
    for part in [
        "Nothing was sent",
        "`iroha sccp light-client advance --network ethereum-mainnet`",
        "with a newer cut",
        // Why there is no proof.
        "building source evidence",
    ] {
        assert!(error.contains(part), "{error}");
    }
}

/// A refund needs the epoch of its void as a claim needs that of its burn.
#[test]
fn a_refund_advances_at_most_once_and_keeps_the_void_to_compare() {
    let void = SourceEventRefV1::Evm {
        tx_hash: [0x71; 32],
        event: iroha_sccp_rpc::builders::ethereum::EthereumEventV1::Void {
            first_log_index: 0,
            log_count: 1,
        },
    };
    let (mut stored, mut source, now) = recorded(
        voided_log([0x33; 20], [0x47; 32], 7),
        EthereumEventSelectorV1::Void(EthereumLogRangeV1 {
            first_log_index: 0,
            log_count: 1,
        }),
    );
    let refund = |stored: &LightClientReplayV1, source: &Source| {
        source.select(0);
        let catch_up = CatchUp::alone(NETWORK);
        build(
            stored,
            stored.clone(),
            source,
            Wanted::Void(&void),
            catch_up,
            now,
        )
    };
    let first = refund(&stored, &source).unwrap();
    assert_eq!(first.advances.len(), 1);
    assert_eq!(first.advances[0].network, NETWORK);
    assert_eq!(first.advances[0].expected_state_hash, None);
    // The caller refuses a void of another message before it sends the advance.
    let SccpNormalizedEventV1::Void {
        first_nonce,
        count,
        message_id_or_zero,
        ..
    } = &first.event
    else {
        panic!("another event than the void: {:?}", first.event);
    };
    assert_eq!(
        (*first_nonce, *count, *message_id_or_zero),
        (7, 1, [0x47; 32])
    );

    // Two epochs are more than one advance brings.
    source.needs = PERIOD + 2;
    let Err(error) = refund(&stored, &source) else {
        panic!("one advance is not enough");
    };
    let error = error.to_string();
    for part in [
        "no proof of the void yet",
        "Nothing was sent",
        "`iroha sccp light-client advance --network ethereum-mainnet`",
        "run the refund again with a newer cut",
    ] {
        assert!(error.contains(part), "{error}");
    }
    source.needs = PERIOD + 1;

    // Once Taira stores the epoch, the refund goes on without another advance.
    stored.advance(&first.advances[0].advance, now).unwrap();
    let second = refund(&stored, &source).unwrap();
    assert!(second.advances.is_empty());
    assert_eq!(second.event, first.event);
    assert_eq!(second.source.proof, source.evidence.proof);
}

#[test]
fn an_advance_is_only_for_a_missing_epoch() {
    let (_, payload, mut stored, mut source, now) = fixture();
    stored.advance(&source.advance, now).unwrap();
    source.from = PERIOD + 1;

    // This one brings no epoch that is not stored, so the first error is the answer.
    source.needs = PERIOD + 2;
    let Err(error) = plain(&stored, &source, &payload, now) else {
        panic!("there is no proof");
    };
    let error = error.to_string();
    assert!(error.contains("the block is pruned"), "{error}");
    assert!(!error.contains("progress"), "{error}");

    // This one brings an epoch, but the sources had only failed for a moment.
    source.needs = PERIOD + 1;
    source.advance = SyntheticBeaconChainV1::mainnet()
        .catch_up_advance(PERIOD + 1, PERIOD + 2)
        .to_bytes()
        .unwrap();
    source.failures.set(source.selections());
    let evidence = plain(&stored, &source, &payload, now).unwrap();
    assert_eq!(source.failures.get(), 0);
    assert!(evidence.advances.is_empty());
}

#[test]
fn a_whole_advance_is_preferred_to_one_that_a_source_cut_short() {
    let (_, _, original, source, now) = fixture();
    use Serves::{Behind, Midway, Whole};
    for (serves, from) in [
        ([Whole, Whole], Some(0)),
        ([Midway, Whole], Some(1)),
        ([Behind, Whole], Some(1)),
        // With no source left that finishes, a partial one is taken.
        ([Midway, Midway], None),
        ([Midway, Behind], Some(0)),
    ] {
        source.select(0);
        source.serves.set(serves);
        let advance = verified_advance(&source, &original, now).unwrap();
        assert_eq!(advance, source.advance);
        assert!(from.is_none_or(|from| source.selection() == from));
    }
    source.serves.set([Behind; 2]);
    let error = verified_advance(&source, &original, now).unwrap_err();
    assert!(error.to_string().contains("an older head"), "{error}");
}

#[test]
fn recipient_bundle_rejects_substituted_payload_and_keeps_source_retries_finite() {
    let (_, mut payload, original, source, now) = fixture();
    payload[0] ^= 1;
    assert!(
        build(
            &original,
            original.clone(),
            &source,
            Wanted::Burn(&event(), &payload),
            CatchUp::Bundled(1),
            now
        )
        .is_err()
    );
    assert_eq!(
        source.selected.get(),
        2,
        "the proof is built once from each source before and after the advance"
    );
    assert_eq!(original.light_client().unwrap().head.latest_set_id, PERIOD);
}

#[test]
fn recipient_recovery_intent_cannot_change_mode_registration_authority_or_bound() {
    let authority = AccountId::new(
        KeyPair::from_seed(vec![0x60; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let other = AccountId::new(
        KeyPair::from_seed(vec![0x61; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let original = claim_intent(NETWORK, "0x01", None, &authority, true, true, 4).unwrap();
    assert_eq!(
        original,
        claim_intent(NETWORK, "0x01", None, &authority, true, true, 4).unwrap()
    );
    for altered in [
        claim_intent(NETWORK, "0x01", None, &authority, false, true, 4),
        claim_intent(NETWORK, "0x01", None, &authority, true, false, 4),
        claim_intent(NETWORK, "0x01", None, &authority, true, true, 5),
        claim_intent(NETWORK, "0x01", None, &other, true, true, 4),
        claim_intent(NETWORK, "0x02", None, &authority, true, true, 4),
    ] {
        assert_ne!(original, altered.unwrap());
    }
}
