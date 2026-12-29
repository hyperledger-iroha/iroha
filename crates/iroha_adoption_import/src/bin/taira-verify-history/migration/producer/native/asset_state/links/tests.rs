//! One row of each kind in its original form. All accounts and digests are synthetic.
use super::*;
use crate::migration::producer::native::{TAIRA_DISCRIMINANT, asset_state::text};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    sccp::escrow::sccp_taira_xor_asset_definition_id as asset,
};
use iroha_model_base::topology::DataSpaceId;

fn who(n: u8) -> AccountController {
    let pair = KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519);
    AccountController::single(pair.public_key().clone())
}

fn id(n: u8) -> AccountId {
    who(n).account_id().unwrap()
}

fn network() -> NetworkId {
    NetworkId::from(HashOf::from_untyped_unchecked(Hash::new(b"genesis")))
}

fn contract() -> ContractAddress {
    ContractAddress::derive(&network(), &id(9), 1, DataSpaceId::new(0)).unwrap()
}

/// Three ordinary accounts, and the account of the contract under the number 4.
fn accounts() -> Addresses {
    let mut ids = Addresses::from([1, 2, 3].map(|n| (text(&who(n)).unwrap(), id(n).to_string())));
    ids.insert(text(&who(4)).unwrap(), contract().subject_id().to_string());
    ids
}

/// The digest of an account in a path of the original network.
fn before(n: u8) -> String {
    digest(&text(&who(n)).unwrap())
}

fn bank() -> Fi {
    Fi {
        asset_definition_id: asset(),
        fi_account_id: who(2),
        revision: 3,
        enabled: true,
    }
}

fn attestation() -> Attestation {
    Attestation {
        asset_definition_id: asset(),
        account_id: who(1),
        fi_account_id: who(2),
        reference_digest: [5; 32],
        revision: 4,
        enabled: true,
    }
}

fn approval(wallet: u8, revision: u64) -> Link {
    Link {
        asset_definition_id: asset(),
        account_id: who(wallet),
        fi_account_id: who(2),
        reference_digest: [5; 32],
        fi_revision: 3,
        attestation_revision: 4,
        revision,
        enabled: true,
        controller: Some(contract()),
        waterfall: true,
        reverse_waterfall: false,
    }
}

/// The original bytes of an approval that fits the attestation of the shared fixture.
pub(in crate::migration::producer::native::asset_state) fn sample(
    wallet: &AccountController,
    bank: &AccountController,
    revision: u64,
) -> Vec<u8> {
    referring(wallet, bank, revision, [5; 32])
}

/// The same approval with this reference of the institution.
pub(in crate::migration::producer::native::asset_state) fn referring(
    wallet: &AccountController,
    bank: &AccountController,
    revision: u64,
    reference_digest: [u8; 32],
) -> Vec<u8> {
    norito::encode_canonical(&Link {
        account_id: wallet.clone(),
        fi_account_id: bank.clone(),
        reference_digest,
        ..approval(1, revision)
    })
    .unwrap()
}

#[test]
fn a_contract_reads_the_same_rule_under_its_new_account() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let def = digest(&asset().to_string());
    let row = |revision| {
        norito::encode_canonical(&AssetUidPolicyReaderV1 {
            asset_definition_id: asset(),
            controller: contract(),
            revision,
            enabled: false,
        })
        .unwrap()
    };
    let new = digest(&contract().subject_id().to_string());
    let path: StatePath = format!("{READER}/{def}/{}", before(4)).parse().unwrap();
    assert_eq!(
        reader(&path, row(2), &ids),
        Ok((format!("{READER}/{def}/{new}"), row(2)))
    );
    assert_eq!(reader(&path, row(0), &ids), Err(1623));
    assert_eq!(reader(&path, vec![1], &ids), Err(1623));
    // The address of a contract that has no account in the State.
    assert_eq!(reader(&path, row(2), &Addresses::new()), Err(1623));
    let other = format!("{READER}/{def}/{}", before(1)).parse().unwrap();
    assert_eq!(reader(&other, row(2), &ids), Err(1099));
}

#[test]
fn the_approval_of_an_owner_moves_with_both_accounts_and_keeps_its_terms() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let def = digest(&asset().to_string());
    let path =
        |wallet: u8| -> StatePath { format!("{LINK}/{def}/{}", before(wallet)).parse().unwrap() };
    let row = |wallet, revision| norito::encode_canonical(&approval(wallet, revision)).unwrap();
    // An ordinary wallet, and a contract that holds the asset itself.
    for (wallet, account) in [(1, id(1)), (4, contract().subject_id())] {
        let (key, raw, named) = link(&path(wallet), &row(wallet, 6), &ids).unwrap();
        assert_eq!(
            key,
            format!("{LINK}/{def}/{}", digest(&account.to_string()))
        );
        assert_eq!(named, (def.clone(), id(2)));
        let new: AssetFiLinkV1 = canonical(&raw, 0).unwrap();
        assert_eq!((new.account_id, new.fi_account_id), (account, id(2)));
        assert_eq!(new.controller, Some(contract()));
        assert_eq!(new.reference_digest, [5; 32]);
        assert_eq!(
            (new.fi_revision, new.attestation_revision, new.revision),
            (3, 4, 6)
        );
        assert_eq!(
            (new.enabled, new.waterfall, new.reverse_waterfall),
            (true, true, false)
        );
    }
    assert_eq!(link(&path(1), &row(1, 0), &ids).err(), Some(1624));
    assert_eq!(link(&path(1), &[1], &ids).err(), Some(1624));
    assert_eq!(link(&path(3), &row(1, 6), &ids).err(), Some(1099));
    // Nobody is the institution of his own wallet.
    assert_eq!(link(&path(2), &row(2, 6), &ids).err(), Some(1624));
    // An account that the address table does not name.
    assert_eq!(link(&path(5), &row(5, 6), &ids).err(), Some(1098));
}

/// A receipt whose contract ran as the account `subject`, or a payment of the owner himself.
fn paid(subject: Option<u8>) -> Receipt {
    Receipt {
        asset_incarnation: AxtAssetIncarnationV1::try_from_bytes(Hash::new(b"asset").into())
            .unwrap(),
        network: network(),
        execution_call_hash: Hash::new(b"call"),
        instruction_hash: Hash::new(b"the instruction with the original accounts"),
        instruction: Order {
            asset_definition_id: asset(),
            account_id: who(1),
            amount: Quantity::from(70_u32),
            expected_link_revision: 6,
            expected_policy_revision: 7,
        },
        authority: who(3),
        controller: subject.map(|n| Frame {
            address: contract(),
            subject: who(n),
            entrypoint: "pay".to_owned(),
        }),
        fi: bank(),
        attestation: attestation(),
        link: approval(1, 6),
        uid: [8; 32],
        uid_policy_revision: 7,
        uid_policy_hash: Hash::new(b"rule"),
        execution_height: 100,
        execution_time_ms: 200,
        transcript_index: 2,
    }
}

#[test]
fn a_receipt_names_the_new_instruction_and_keeps_the_facts_of_the_old_network() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let def = digest(&asset().to_string());
    let call = hex::encode(Hash::new(b"call").as_ref());
    let path = |wallet: &str, index: u64| -> StatePath {
        format!("{RECEIPT}{def}/{wallet}/{call}/{index}")
            .parse()
            .unwrap()
    };
    let at = path(&before(1), 2);
    for subject in [None, Some(4)] {
        let old = norito::encode_canonical(&paid(subject)).unwrap();
        let (key, raw) = receipt(&at, &old, &ids).unwrap();
        assert_eq!(key, path(&digest(&id(1).to_string()), 2).to_string());
        let new: AssetFiTransferReceiptV1 = canonical(&raw, 0).unwrap();
        // The opening of the State makes this digest again and compares.
        let whole = InstructionBox::from(new.instruction.clone());
        let whole = Hash::new(norito::encode_canonical(&whole).unwrap());
        assert_eq!(new.instruction_hash, whole);
        assert_ne!(new.instruction_hash, paid(subject).instruction_hash);
        assert_eq!(new.instruction.account_id, id(1));
        assert_eq!(new.instruction.amount, Quantity::from(70_u32));
        assert_eq!(
            (
                new.instruction.expected_link_revision,
                new.instruction.expected_policy_revision
            ),
            (6, 7)
        );
        assert_eq!(new.authority, id(3));
        let ran = new
            .controller
            .map(|frame| (frame.address, frame.subject, frame.entrypoint));
        let expected = subject.map(|_| (contract(), contract().subject_id(), "pay".to_owned()));
        assert_eq!(ran, expected);
        // The three records inside are the ones of the same accounts.
        assert_eq!(new.fi.fi_account_id, id(2));
        assert_eq!(
            (new.attestation.account_id, new.attestation.fi_account_id),
            (id(1), id(2))
        );
        assert_eq!(
            (new.link.account_id, new.link.fi_account_id),
            (id(1), id(2))
        );
        // The call, the rule and the time are facts, and nobody makes them again.
        assert_eq!(new.execution_call_hash, Hash::new(b"call"));
        assert_eq!(new.uid_policy_hash, Hash::new(b"rule"));
        assert_eq!((new.network, new.uid), (network(), [8; 32]));
        assert_eq!(
            (
                new.uid_policy_revision,
                new.execution_height,
                new.execution_time_ms,
                new.transcript_index
            ),
            (7, 100, 200, 2)
        );
    }
    let row = norito::encode_canonical(&paid(Some(4))).unwrap();
    for wrong in [path(&before(1), 3), path(&before(3), 2)] {
        assert_eq!(receipt(&wrong, &row, &ids), Err(1099));
    }
    // A contract that ran as somebody else.
    let row = norito::encode_canonical(&paid(Some(3))).unwrap();
    assert_eq!(receipt(&at, &row, &ids), Err(1625));
    assert_eq!(receipt(&at, &[1], &ids), Err(1625));
}

/// The author of a contract names its entries, an institution its references and the owner of the
/// asset the UIDs. A whole address and the digest of one can stand there. The receipt goes on with
/// them, and one that no rule converted is still found.
#[test]
fn what_a_caller_chose_in_a_receipt_stops_nothing() {
    use super::super::Rekey;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let traces = Rekey::new(&ids, std::iter::empty())
        .unwrap()
        .traces()
        .unwrap();
    let address = text(&who(3)).unwrap();
    let chosen: [u8; 32] = Hash::new(&address).into();
    let mut old = paid(Some(4));
    if let Some(frame) = &mut old.controller {
        frame.entrypoint.clone_from(&address);
    }
    old.uid = chosen;
    old.attestation.reference_digest = chosen;
    old.link.reference_digest = chosen;
    let row = norito::encode_canonical(&old).unwrap();
    let at: StatePath = format!(
        "{RECEIPT}{}/{}/{}/2",
        digest(&asset().to_string()),
        before(1),
        hex::encode(Hash::new(b"call").as_ref())
    )
    .parse()
    .unwrap();
    assert!(traces.holds(&at, Some(&row)));
    let (key, raw) = receipt(&at, &row, &ids).unwrap();
    let key: StatePath = key.parse().unwrap();
    assert!(!traces.holds(&key, Some(&raw)));
    assert!(!traces.mentions(&key, Some(&raw)));
    let new: AssetFiTransferReceiptV1 = canonical(&raw, 0).unwrap();
    assert_eq!(new.controller.unwrap().entrypoint, address);
    assert_eq!(new.uid, chosen);
    assert_eq!(new.attestation.reference_digest, chosen);
    assert_eq!(new.link.reference_digest, chosen);
    // The same words in a row where nobody chooses anything.
    let other: StatePath = "lc/words".parse().unwrap();
    assert!(traces.holds(&other, Some(address.as_bytes())));
}

#[test]
fn an_institution_and_its_attestation_give_their_original_places() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let (place, record) = bank().moved(&ids).unwrap();
    assert_eq!(place, before(2));
    assert_eq!(
        (record.fi_account_id, record.revision, record.enabled),
        (id(2), 3, true)
    );
    let (places, record) = attestation().moved(&ids).unwrap();
    assert_eq!(places, [before(1), before(2)]);
    assert_eq!((record.account_id, record.fi_account_id), (id(1), id(2)));
    assert_eq!(
        (record.reference_digest, record.revision, record.enabled),
        ([5; 32], 4, true)
    );
    let nobody = Addresses::new();
    assert_eq!(bank().moved(&nobody).err(), Some(1098));
    assert_eq!(attestation().moved(&nobody).err(), Some(1098));
}
