use super::*;
use iroha_adoption_import::rekey_controller_id;
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::account::{MultisigMember, MultisigPolicy, address::ChainDiscriminantGuard};

fn fixture(seed: u8, addresses: &mut Map) -> (AccountController, AccountId) {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let old = AccountController::Single(key.public_key().clone());
    let literal =
        retired_literal(&predecessor_id_bytes(&old).unwrap(), TAIRA_DISCRIMINANT).unwrap();
    let id = AccountId::new(key.public_key().clone());
    addresses.insert(literal, id.to_string());
    (old, id)
}
fn text<T: norito::NoritoSerialize>(v: &T) -> String {
    let mut out = String::new();
    json::write_canonical_base64_json(v, &mut out);
    out
}

/// A copy of the old account type. The old release puts no limit on the size of a policy.
#[derive(Encode)]
enum Controller {
    #[codec(index = 0)]
    Single(PublicKey),
    #[codec(index = 1)]
    Multisig(Policy),
}

#[derive(Encode)]
struct Policy {
    version: u8,
    threshold: u16,
    members: Vec<Member>,
}

#[derive(Encode)]
struct Member {
    key: PublicKey,
    weight: u16,
}

#[derive(Encode)]
struct Call {
    trigger_id: Option<TriggerId>,
    authority: Option<Controller>,
}

#[derive(Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::model::EventFilterBox")]
enum Declared {
    #[codec(index = 3)]
    ExecuteTrigger(Call),
}

/// The Base64 text of a filter for the calls of one account, as the old release writes it. One
/// of these keys is enough to sign for the account.
pub(in super::super::super) fn by_call(mut keys: Vec<PublicKey>) -> String {
    keys.sort_unstable();
    let authority = if keys.len() == 1 {
        Controller::Single(keys.remove(0))
    } else {
        Controller::Multisig(Policy {
            version: 1,
            threshold: 1,
            members: keys
                .into_iter()
                .map(|key| Member { key, weight: 1 })
                .collect(),
        })
    };
    let filter = Declared::ExecuteTrigger(Call {
        trigger_id: None,
        authority: Some(authority),
    });
    STANDARD.encode(norito::encode_canonical(&filter).unwrap())
}
#[test]
fn asset_data_and_manifest_keep_owner_definition_scope_both_endpoints_and_mask() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (src, a) = fixture(12, &mut addresses);
    let (dst, b) = fixture(15, &mut addresses);
    let def: AssetDefinitionId = AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap();
    let asset = RetiredAsset {
        account: src.clone(),
        definition: def.clone(),
        scope: AssetBalanceScope::Global,
    };
    let filter = RetiredData::Asset(RetiredAssetFilter {
        id_matcher: Some(asset),
        asset_definition_matcher: Some(def.clone()),
        transfer_source_account_matcher: Some(src),
        transfer_destination_account_matcher: Some(dst),
        event_set: AssetEventSet::Transferred,
    });
    let expected = DataEventFilter::Asset(
        AssetEventFilter::new()
            .for_asset(AssetId::new(def.clone(), a.clone()))
            .for_asset_definition(def)
            .for_transfer_source_account(a)
            .for_transfer_destination_account(b)
            .for_events(AssetEventSet::Transferred),
    );
    let raw = text(&filter);
    assert_eq!(
        action("data_triggers", &raw, &addresses).unwrap(),
        Some(text(&expected))
    );
    // The published rule gives a single key the ID that this release derives from the key. So a
    // selector that names an unregistered account still watches the same key.
    assert_eq!(
        action("data_triggers", &raw, &Map::new()).unwrap(),
        Some(text(&expected))
    );
    let wrapped = RetiredBox::Data(filter);
    assert_eq!(
        manifest(&text(&wrapped), &addresses).unwrap(),
        EventFilterBox::Data(expected)
    );
}
#[test]
fn call_preserves_the_original_trigger_and_authority_and_rejects_corruption() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (controller, account) = fixture(7, &mut addresses);
    let tag: TriggerId = "scheduled".parse().unwrap();
    let old = RetiredCall {
        trigger_id: Some(tag.clone()),
        authority: Some(controller),
    };
    let result = ExecuteTriggerEventFilter::new()
        .for_trigger(tag)
        .under_authority(account);
    let encoded = text(&old);
    assert_eq!(
        action("by_call_triggers", &encoded, &addresses).unwrap(),
        Some(text(&result))
    );
    assert_eq!(
        manifest(&text(&RetiredBox::ExecuteTrigger(old)), &addresses).unwrap(),
        EventFilterBox::ExecuteTrigger(result)
    );
    let mut corrupted = STANDARD
        .decode(json::from_str::<String>(&encoded).unwrap())
        .unwrap();
    *corrupted.last_mut().unwrap() ^= 1;
    assert_eq!(
        action(
            "by_call_triggers",
            &json::to_json(&STANDARD.encode(corrupted)).unwrap(),
            &addresses
        ),
        Err(865)
    );
}

/// The ID that the published rule gives an account of the old network.
fn published(old: &AccountController) -> AccountId {
    let id = rekey_controller_id(&predecessor_id_bytes(old).unwrap()).unwrap();
    AccountId::from_id_bytes(id)
}

/// The old release takes any controller here. Nobody checks that such an account exists.
#[test]
fn a_call_filter_may_name_an_account_that_nobody_registered() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (single, _) = fixture(7, &mut addresses);
    let (_, other) = fixture(8, &mut addresses);
    let member = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    let member = MultisigMember::new(member.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    for old in [single, AccountController::Multisig(policy)] {
        let literal =
            retired_literal(&predecessor_id_bytes(&old).unwrap(), TAIRA_DISCRIMINANT).unwrap();
        let by_rule = ExecuteTriggerEventFilter::new().under_authority(published(&old));
        let raw = text(&RetiredCall {
            trigger_id: None,
            authority: Some(old),
        });
        assert_eq!(
            action("by_call_triggers", &raw, &Map::new()).unwrap(),
            Some(text(&by_rule))
        );
        // A registered account keeps the ID of the account table, whatever the rule says.
        let listed = Map::from([(literal.clone(), other.to_string())]);
        assert_eq!(
            action("by_call_triggers", &raw, &listed).unwrap(),
            Some(text(
                &ExecuteTriggerEventFilter::new().under_authority(other.clone())
            ))
        );
        // A table that holds something else than an address is never replaced by the rule.
        let broken = Map::from([(literal, "nobody".to_owned())]);
        assert_eq!(action("by_call_triggers", &raw, &broken), Err(902));
    }
}

#[test]
fn account_and_escrow_filters_move_each_account_and_keep_the_rest() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (first, a) = fixture(21, &mut addresses);
    let (second, b) = fixture(22, &mut addresses);
    let escrow = EscrowId::new(iroha_crypto::Hash::new(b"escrow"));
    let account = |id_matcher| {
        RetiredData::Account(RetiredAccountFilter {
            id_matcher,
            event_set: AccountEventSet::MetadataInserted,
        })
    };
    let by_account = AccountEventFilter::new().for_events(AccountEventSet::MetadataInserted);
    let pairs = [
        (
            account(Some(first.clone())),
            DataEventFilter::Account(by_account.clone().for_account(a.clone())),
        ),
        (account(None), DataEventFilter::Account(by_account)),
        (
            RetiredData::Escrow(RetiredEscrowFilter {
                escrow_matcher: Some(escrow),
                seller_matcher: Some(first),
                buyer_matcher: Some(second),
                status_matcher: Some(AssetEscrowStatus::Disputed),
                event_set: EscrowEventSet::all(),
            }),
            DataEventFilter::Escrow(
                EscrowEventFilter::new()
                    .for_events(EscrowEventSet::all())
                    .for_escrow(escrow)
                    .for_seller(a)
                    .for_buyer(b)
                    .for_status(AssetEscrowStatus::Disputed),
            ),
        ),
    ];
    for (old, new) in pairs {
        let (old, new) = (text(&old), text(&new));
        let expected = (old != new).then_some(new);
        assert_eq!(action("data_triggers", &old, &addresses).unwrap(), expected);
    }
}

/// With the test above and the one of assets these are all 28 kinds of the old release.
#[test]
fn every_kind_without_an_account_keeps_its_bytes() {
    use DataEventFilter as New;
    let definition = AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap();
    let kinds = [
        New::Any,
        New::Peer(PeerEventFilter::new()),
        New::Domain(DomainEventFilter::new()),
        New::AssetDefinition(AssetDefinitionEventFilter::new()),
        New::Nft(NftEventFilter::new()),
        New::Rwa(RwaEventFilter::new()),
        New::Trigger(TriggerEventFilter::new()),
        New::Role(RoleEventFilter::new()),
        New::Configuration(ConfigurationEventFilter::new()),
        New::Executor(ExecutorEventFilter::new()),
        New::Proof(ProofEventFilter::new()),
        New::VerifyingKey(VerifyingKeyEventFilter::new()),
        New::RuntimeUpgrade(RuntimeUpgradeEventFilter::new()),
        New::Soradns(SoradnsDirectoryEventFilter::new()),
        New::Sorafs(SorafsGatewayEventFilter::new()),
        New::Musubi(MusubiEventFilter::new()),
        New::SpaceDirectory(SpaceDirectoryEventFilter::new()),
        New::Oracle(OracleEventFilter::new()),
        New::Social(SocialEventFilter::new()),
        New::Bridge(BridgeEventFilter::new()),
        New::Governance(GovernanceEventFilter::new()),
        New::GameSession(Some(iroha_crypto::Hash::new(b"session"))),
        New::Sccp(SccpEventFilter::new()),
        New::KagemushaLoadCommitted(Some([7; 32])),
        New::Bond(Some(definition)),
    ];
    assert_eq!(kinds.len(), 28 - 3);
    for kind in kinds {
        let raw = text(&kind);
        assert_eq!(
            action("data_triggers", &raw, &Map::new()),
            Ok(None),
            "{kind:?}"
        );
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::filters::model::DataEventFilter")]
enum LaterData {
    #[codec(index = 28)]
    Unknown,
}

#[test]
fn a_kind_that_the_old_release_does_not_know_is_refused() {
    let raw = text(&LaterData::Unknown);
    assert_eq!(action("data_triggers", &raw, &Map::new()), Err(862));
}

/// A protocol account of the network can be named before anybody registers it. It has no key, so
/// it must not become an ordinary account.
#[test]
fn a_named_account_of_the_network_keeps_its_kind() {
    use iroha_adoption_import::{PredecessorDerivation, retired_controller};
    use iroha_data_model::account::protocol_domains;

    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let domain = protocol_domains::PROFILE_KEYLESS_ROLE;
    let fields = [
        b"sora-nexus-v1".to_vec(),
        b"gov.slash_receiver_account".to_vec(),
    ];
    let retired = PredecessorDerivation::NonSigningKey(fields.to_vec()).retired_id(domain);
    let old = retired_controller(&retired).unwrap();
    let id = AccountId::protocol(domain, &[&fields[0], &fields[1]]);
    assert_ne!(published(&old), id);
    let raw = text(&RetiredCall {
        trigger_id: None,
        authority: Some(old),
    });
    assert_eq!(
        action("by_call_triggers", &raw, &Map::new()).unwrap(),
        Some(text(&ExecuteTriggerEventFilter::new().under_authority(id)))
    );
}

/// The old release limits no text in a filter. A stored trigger with a longer selector goes to the
/// archive. A manifest has no archive for a single declaration, so there it must convert.
#[test]
fn a_declared_filter_may_be_longer_than_the_one_of_a_stored_trigger() {
    let referendum = "r".repeat(1 << 20);
    let data = DataEventFilter::Governance(GovernanceEventFilter::new().for_referendum(referendum));
    assert_eq!(action("data_triggers", &text(&data), &Map::new()), Err(903));
    let filter = EventFilterBox::Data(data);
    let raw = json::to_json(&filter).unwrap();
    assert!(!too_large(&raw));
    assert_eq!(manifest(&raw, &Map::new()), Ok(filter));
}

/// The old release takes a policy that this one cannot hold. That is no damage.
#[test]
fn a_policy_above_the_limit_is_told_from_a_damaged_filter() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // Fifty ML-DSA-87 members have 260,066 encoded bytes, and each one takes 5,201.
    let mut keys: Vec<_> = (1..=51)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa87))
        .map(|pair| pair.public_key().clone())
        .collect();
    let declared = |keys: &[PublicKey]| json::to_json(&by_call(keys.to_vec())).unwrap();
    let large = declared(&keys);
    keys.pop();
    // The copy without a limit writes the same bytes as the type of the conversion.
    let members = keys.iter().map(|key| MultisigMember::new(key.clone(), 1));
    let policy = MultisigPolicy::new(1, members.collect::<Result<_, _>>().unwrap()).unwrap();
    let fits = declared(&keys);
    for (raw, controller) in [
        (&fits, AccountController::Multisig(policy)),
        (
            &declared(&keys[..1]),
            AccountController::Single(keys[0].clone()),
        ),
    ] {
        assert!(!too_large(raw));
        let by_rule = ExecuteTriggerEventFilter::new().under_authority(published(&controller));
        assert_eq!(
            manifest(raw, &Map::new()),
            Ok(EventFilterBox::ExecuteTrigger(by_rule))
        );
        let filter = RetiredBox::ExecuteTrigger(RetiredCall {
            trigger_id: None,
            authority: Some(controller),
        });
        assert_eq!(raw, &text(&filter));
    }

    assert_eq!(manifest(&large, &Map::new()), Err(907));
    assert!(too_large(&large));
    let mut damaged = STANDARD
        .decode(json::from_str::<String>(&large).unwrap())
        .unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    let damaged = json::to_json(&STANDARD.encode(damaged)).unwrap();
    assert_eq!(manifest(&damaged, &Map::new()), Err(907));
    assert!(!too_large(&damaged));
}
