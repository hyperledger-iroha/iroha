//! Chains of synthetic choices. The keys come from fixed seeds.
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::runtime::definition::{DefinitionId, SelectionId};

use super::{
    super::{
        AllowedTransactions, NamedTransaction,
        tests::{Files, choices, release},
    },
    *,
};

fn refusal<T>(result: Result<T, CutError>) -> &'static str {
    match result {
        Ok(_) => panic!("accepted"),
        Err(error) => error.reason(),
    }
}

/// Every single value that shapes the State at A or its approval, changed once.
#[test]
fn nothing_that_shapes_the_state_at_a_may_differ() {
    let refused = |change: fn(&mut Choices), reason: &str| {
        let (old, mut new) = (choices(), choices());
        change(&mut new);
        assert_ne!(old, new);
        let said = refusal(compare((&old, &release()), (&new, &release())));
        assert!(said.contains(reason), "{reason}: {said}");
    };
    let cut = "another last old block";
    refused(|c| c.source.network[0] ^= 1, cut);
    refused(|c| c.source.foundation_height += 1, cut);
    refused(|c| c.source.foundation_block[0] ^= 1, cut);
    refused(|c| c.source.height += 1, cut);
    refused(|c| c.source.block[0] ^= 1, cut);
    refused(|c| c.source.result[0] ^= 1, cut);
    refused(|c| c.source.consensus[0] ^= 1, cut);
    refused(|c| c.source.execution_world[0] ^= 1, cut);
    refused(|c| c.source.post_state[0] ^= 1, cut);
    refused(|c| c.source.snapshot_sha256[0] ^= 1, cut);
    refused(|c| c.source.npos_sha256[0] ^= 1, cut);
    refused(|c| c.source.history[0][0] ^= 1, cut);
    refused(|c| c.source.committee.swap(0, 1), cut);
    refused(|c| c.chain.push('x'), cut);
    let state = "another converted State";
    refused(|c| c.carried.source_snapshot[0] ^= 1, state);
    refused(|c| c.carried.converted_state[0] ^= 1, state);
    refused(|c| c.carried.published_source[0] ^= 1, state);
    refused(|c| c.carried.monetary_rows[0] ^= 1, state);
    refused(|c| c.carried.external_index[0] ^= 1, state);
    refused(|c| c.carried.external_receipts[0] ^= 1, state);
    refused(|c| c.carried.all_index[0] ^= 1, state);
    refused(|c| c.carried.all_receipts[0] ^= 1, state);
    refused(|c| c.carried.obligations[0] ^= 1, state);
    refused(
        |c| c.runtime_certificate_sha256[0] ^= 1,
        "another operation 1",
    );
    let contract = "treat a contract otherwise";
    refused(|c| c.dispositions_sha256[0] ^= 1, contract);
    refused(|c| c.refused_triggers.count += 1, contract);
    refused(|c| c.refused_triggers.sha256[0] ^= 1, contract);
    refused(|c| c.stopped_sponsorships.count += 1, contract);
    refused(|c| c.stopped_sponsorships.sha256[0] ^= 1, contract);
    refused(|c| c.lanes.clear(), "other lanes");
    refused(|c| c.lanes_sha256[0] ^= 1, "other lanes");
    refused(|c| c.reservations.count += 1, "other multisig names");
    refused(|c| c.reservations.sha256[0] ^= 1, "other multisig names");
    refused(
        |c| c.accepted_offline_remainders.clear(),
        "other offline money",
    );
}

#[test]
fn a_new_release_keeps_the_network_and_the_runtime_definitions() {
    let refused = |change: fn(&mut Release), reason: &str| {
        let mut new = release();
        change(&mut new);
        let mut later = choices();
        later.evidence[0] ^= 1;
        let said = refusal(compare((&choices(), &release()), (&later, &new)));
        assert!(said.contains(reason), "{reason}: {said}");
    };
    refused(|r| r.network[0] ^= 1, "another network");
    refused(|r| r.validator.push('x'), "another program");
    let definitions = "other runtime definitions";
    refused(|r| r.selection = SelectionId([9; 32]), definitions);
    refused(|r| r.selection_sha256[0] ^= 1, definitions);
    refused(|r| r.published_sha256[0] ^= 1, definitions);
    refused(|r| r.controllers = DefinitionId([9; 32]), definitions);
    refused(|r| r.keyed_schema[0] ^= 1, definitions);
    refused(|r| r.stock_selected ^= true, definitions);
}

/// Every value that may differ, changed once. A reader learns the name of exactly this one.
#[test]
fn each_value_that_may_differ_is_named() {
    let named = |change: fn(&mut Release), wanted: Difference| {
        let mut new = release();
        change(&mut new);
        let mut later = choices();
        let compared = |later: &Choices| compare((&choices(), &release()), (later, &new));
        // Other programs with the statements about the old ones.
        assert!(refusal(compared(&later)).contains("an evidence file of their own"));
        later.evidence[0] ^= 1;
        assert_eq!(compared(&later).unwrap(), [wanted, Difference::Evidence]);
    };
    named(|r| r.image_size += 1, Difference::Node);
    named(|r| r.image_sha256[0] ^= 1, Difference::Node);
    named(|r| r.build_sha256[0] ^= 1, Difference::Node);
    named(|r| r.runtime_release[0] ^= 1, Difference::Node);
    named(|r| r.source.features_sha256[0] ^= 1, Difference::Node);
    named(
        |r| r.source.seat_signer_sha256[0] ^= 1,
        Difference::SeatSigner,
    );
    named(|r| r.source.cut_run_sha256[0] ^= 1, Difference::CutRun);
    named(
        |r| r.source.verify_history_sha256[0] ^= 1,
        Difference::StateConverter,
    );
    named(
        |r| r.source.cut_transactions_sha256[0] ^= 1,
        Difference::TransactionProgram,
    );
    named(|r| r.source.commit = "3".repeat(40), Difference::Commit);
    named(|r| r.source.tree = "3".repeat(40), Difference::Commit);
    named(|r| r.source.signer = "B".repeat(40), Difference::CommitKey);
    named(|r| r.source.record_sha256[0] ^= 1, Difference::BuildRecord);
    named(|r| r.review_sha256[0] ^= 1, Difference::Review);

    let compared = |change: fn(&mut Choices)| {
        let mut later = choices();
        change(&mut later);
        compare((&choices(), &release()), (&later, &release()))
    };
    let first = Difference::FirstTransaction;
    let second = Difference::SecondTransaction;
    assert_eq!(compared(|c| c.transactions[0][0] ^= 1).unwrap(), [first]);
    assert_eq!(compared(|c| c.transactions[1][0] ^= 1).unwrap(), [second]);
    assert!(compared(|c| c.replaces = [9; 32]).unwrap().is_empty());
    // The same programs with other statements about them.
    assert!(refusal(compared(|c| c.evidence[0] ^= 1)).contains("must be too"));
}

/// The same programs from another commit, as a corrected release has them.
fn corrected(commit: char) -> Release {
    let mut release = release();
    release.source.commit = commit.to_string().repeat(40);
    release.source.record_sha256 = [commit as u8; 32];
    release.source.cut_run_sha256 = [commit as u8; 32];
    release
}

/// The first choices, then a corrected program, then another transaction in A+2.
fn chain() -> [Files; 3] {
    let first = Files::new(&release(), |_| {});
    let second = Files::new(&corrected('3'), |c| c.replaces = first.signed.sha256());
    let third = Files::new(&corrected('3'), |c| {
        c.replaces = second.signed.sha256();
        c.transactions[1] = [25; 32];
    });
    [first, second, third]
}

#[test]
fn a_chain_is_read_from_its_first_link_to_its_last() {
    let [first, second, third] = chain();
    let own = third.programs();
    let nothing = Earlier::default();
    assert_eq!(nothing.replaces(), [0; 32]);
    assert_eq!(nothing.first(own).descriptor, own.descriptor);
    let admitted = nothing.admit(first.signed.choices(), first.programs());
    assert!(admitted.unwrap().is_empty());
    assert!(
        refusal(nothing.admit(second.signed.choices(), second.programs()))
            .contains("those files are missing")
    );

    for links in [
        vec![first.link(), second.link()],
        vec![second.link(), first.link()],
    ] {
        let earlier = Earlier::join(links).unwrap();
        let order = earlier.links().iter().map(|link| link.signed().sha256());
        assert!(order.eq([first.signed.sha256(), second.signed.sha256()]));
        assert_eq!(earlier.replaces(), second.signed.sha256());
        // Operations 1 and 3 name the programs of the first link, whatever came later.
        let named = earlier.first(own);
        assert_eq!(named.descriptor, first.descriptor);
        assert_eq!(named.evidence, first.evidence);
        assert_eq!(
            earlier.admit(third.signed.choices(), own).unwrap(),
            [Difference::SecondTransaction]
        );
    }
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    let changes = earlier.admit(second.signed.choices(), second.programs());
    assert_eq!(
        changes.unwrap(),
        [
            Difference::CutRun,
            Difference::Commit,
            Difference::BuildRecord,
            Difference::Evidence
        ]
    );
}

#[test]
fn a_fork_and_a_missing_link_are_refused() {
    let [first, second, third] = chain();
    let missing = "a link of the chain is missing";
    let fork = "A fork is never allowed";
    assert!(refusal(Earlier::join(vec![second.link()])).contains(missing));
    assert!(refusal(Earlier::join(vec![first.link(), third.link()])).contains(missing));

    // Another replacement for the first choices, and other first choices.
    let other = Files::new(&corrected('4'), |c| c.replaces = first.signed.sha256());
    let links = vec![first.link(), second.link(), other.link()];
    assert!(refusal(Earlier::join(links)).contains(fork));
    let another = Files::new(&release(), |c| c.transactions[0] = [26; 32]);
    assert!(refusal(Earlier::join(vec![first.link(), another.link()])).contains(fork));

    // The present choices are a link too.
    let earlier = Earlier::join(vec![first.link(), second.link()]).unwrap();
    assert!(refusal(earlier.admit(other.signed.choices(), other.programs())).contains(fork));
    let unknown = Files::new(&corrected('4'), |c| c.replaces = [27; 32]);
    assert!(refusal(earlier.admit(unknown.signed.choices(), unknown.programs())).contains(missing));
    let said = refusal(earlier.admit(another.signed.choices(), another.programs()));
    assert!(said.contains("do not replace them"), "{said}");

    // Each link is compared with the one before it, also the four keys.
    let moved = Files::new(&corrected('4'), |c| {
        c.replaces = first.signed.sha256();
        c.carried.converted_state = [28; 32];
    });
    let said = refusal(Earlier::join(vec![first.link(), moved.link()]));
    assert!(said.contains("another converted State"), "{said}");
    let same = Files::new(&release(), |c| c.replaces = first.signed.sha256());
    let said = refusal(Earlier::join(vec![first.link(), same.link()]));
    assert!(said.contains("change nothing"), "{said}");
}

/// The first choices put back into LOCAL after the second ones were signed.
#[test]
fn replaced_choices_are_never_the_present_ones_again() {
    let [first, second, third] = chain();
    let replaced = "these choices were replaced";
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    assert!(refusal(earlier.admit(first.signed.choices(), first.programs())).contains(replaced));
    let earlier = Earlier::join(vec![first.link(), second.link()]).unwrap();
    for old in [&first, &second] {
        assert!(refusal(earlier.admit(old.signed.choices(), old.programs())).contains(replaced));
    }
    earlier
        .admit(third.signed.choices(), third.programs())
        .unwrap();
    // Only the folder of the first one is left: the link in the middle is missing.
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    assert!(
        refusal(earlier.admit(third.signed.choices(), third.programs())).contains("is missing")
    );
}

/// Four keys that sign for themselves cannot bring a link into the chain of the validators.
#[test]
fn a_link_of_other_keys_is_refused() {
    let [first, ..] = chain();
    let keys: [KeyPair; 4] =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 101; 32], Algorithm::BlsNormal));
    let later = Files::new(&corrected('3'), |c| c.replaces = first.signed.sha256());
    let mut choices = later.signed.choices().clone();
    choices.source.committee = keys.each_ref().map(|key| key.public_key().clone());
    let message = choices.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &message));
    let foreign = SignedChoices::assemble(choices, signatures).unwrap();
    let link = Link::open(&foreign.to_bytes().unwrap(), later.programs()).unwrap();
    let said = refusal(Earlier::join(vec![first.link(), link]));
    assert!(said.contains("other validators"), "{said}");
}

#[test]
fn a_link_needs_the_files_that_its_choices_name() {
    let [first, second, _] = chain();
    let file = first.signed.to_bytes().unwrap();
    let open = |descriptor: &[u8], evidence: &[u8]| {
        let programs = Programs {
            descriptor,
            evidence,
        };
        Link::open(&file, programs)
    };
    open(&first.descriptor, &first.evidence).unwrap();
    assert!(refusal(open(&second.descriptor, &first.evidence)).contains("release descriptor"));
    let said = refusal(open(&first.descriptor, &second.evidence));
    assert!(said.contains("not the one that the choices name"), "{said}");
    let mut damaged = file.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(Link::open(&damaged, first.programs()).is_err());

    // Signed evidence that names the programs of another release.
    let wrong = Files::new(&release(), |c| c.evidence = sha(&second.evidence));
    let programs = Programs {
        descriptor: &wrong.descriptor,
        evidence: &second.evidence,
    };
    let said = refusal(Link::open(&wrong.signed.to_bytes().unwrap(), programs));
    assert!(said.contains("names other programs"), "{said}");
}

fn put(folder: &std::path::Path, files: &Files) {
    let link = PrivateDirectory::open_or_create(folder).unwrap();
    let choices = files.signed.to_bytes().unwrap();
    for (name, bytes) in [
        (CHOICES_FILE, &choices),
        (DESCRIPTOR, &files.descriptor),
        (EVIDENCE_FILE, &files.evidence),
    ] {
        link.write_atomic(name, bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
    }
}

#[test]
fn the_links_lie_in_folders_with_the_names_of_their_choices() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let local = PrivateDirectory::open_or_create(home.join("local")).unwrap();
    assert_eq!(Earlier::read(&local).unwrap(), Earlier::default());

    let [first, second, third] = chain();
    let folder = home.join("local").join(FOLDER);
    let place = |files: &Files| folder.join(hex::encode(files.signed.sha256()));
    put(&place(&first), &first);
    put(&place(&second), &second);
    let earlier = Earlier::read(&local).unwrap();
    assert_eq!(earlier.links().len(), 2);
    earlier
        .admit(third.signed.choices(), third.programs())
        .unwrap();

    // A link under another name, and one without its evidence.
    put(&folder.join("2"), &third);
    let said = Earlier::read(&local).unwrap_err();
    assert!(
        said.contains("A link has the name of its choices"),
        "{said}"
    );
    std::fs::rename(folder.join("2"), place(&third)).unwrap();
    assert_eq!(Earlier::read(&local).unwrap().links().len(), 3);
    std::fs::remove_file(place(&third).join(EVIDENCE_FILE)).unwrap();
    let said = Earlier::read(&local).unwrap_err();
    assert!(
        said.contains(EVIDENCE_FILE) && said.contains("must hold"),
        "{said}"
    );
    // The first link is gone.
    std::fs::rename(place(&first), home.join("elsewhere")).unwrap();
    std::fs::rename(place(&third), home.join("third")).unwrap();
    let said = Earlier::read(&local).unwrap_err();
    assert!(said.contains("is missing"), "{said}");
}

/// Three links whose pairs share some transactions, and the present choices after them.
fn renewed() -> [Files; 3] {
    let first = Files::new(&release(), |_| {});
    let second = Files::new(&release(), |c| {
        c.replaces = first.signed.sha256();
        c.transactions[1] = [25; 32];
    });
    let third = Files::new(&release(), |c| {
        c.replaces = second.signed.sha256();
        c.transactions = [[26; 32], [25; 32]];
    });
    [first, second, third]
}

/// New choices may always name new transactions. The old ones stay in the list, because a block
/// that has a certificate is finished.
#[test]
fn the_allowed_transactions_are_the_present_ones_and_then_those_of_the_chain() {
    let [first, second, third] = renewed();
    let earlier = Earlier::join(vec![second.link(), first.link()]).unwrap();
    let present = third.signed.choices();
    let allowed = AllowedTransactions::of(present, third.programs(), &earlier).unwrap();
    assert_eq!(allowed.present(), [[26; 32], [25; 32]]);
    // The guard of the run takes them in this form.
    assert_eq!(
        allowed.earlier(),
        [[[22; 32], [23; 32]], [[22; 32], [25; 32]]]
    );
    let named = |block, digest, replaced| NamedTransaction {
        block,
        sha256: [digest; 32],
        replaced,
    };
    let old = [named("A+1", 22, Some(1)), named("A+2", 23, Some(1))];
    assert_eq!(allowed.at(6002), [named("A+1", 26, None), old[0]]);
    // The second link and the present choices name the same one: it is a present one.
    assert_eq!(allowed.at(6003), [named("A+2", 25, None), old[1]]);
    assert_eq!(allowed.replaced(), old);
    for height in [0, 6001, 6004, u64::MAX] {
        assert!(allowed.at(height).is_empty(), "{height}");
    }

    // Only a checked chain gives the list. A missing link is named, never left out.
    let nothing = Earlier::default();
    let said = refusal(AllowedTransactions::of(present, third.programs(), &nothing));
    assert!(said.contains("those files are missing"), "{said}");
    let choices = first.signed.choices();
    let said = refusal(AllowedTransactions::of(choices, first.programs(), &earlier));
    assert!(said.contains("were replaced"), "{said}");
    let alone = AllowedTransactions::of(choices, first.programs(), &nothing).unwrap();
    assert!(alone.earlier().is_empty() && alone.replaced().is_empty());
    assert_eq!(alone.at(6002), [named("A+1", 22, None)]);
}

/// Otherwise the first block could carry what the four chose for the second one.
#[test]
fn no_transaction_of_the_chain_may_change_its_block() {
    let first = Files::new(&release(), |_| {});
    let earlier = Earlier::join(vec![first.link()]).unwrap();
    for pair in [[[23; 32], [25; 32]], [[26; 32], [22; 32]]] {
        let next = Files::new(&release(), |c| {
            c.replaces = first.signed.sha256();
            c.transactions = pair;
        });
        let said = refusal(earlier.admit(next.signed.choices(), next.programs()));
        assert!(said.contains("for the other new block"), "{said}");
        // Such a link is not a part of a chain either.
        let said = refusal(Earlier::join(vec![first.link(), next.link()]));
        assert!(said.contains("for the other new block"), "{said}");
    }
}

/// A person learns whose transaction stands in a block, and why an old one is right.
#[test]
fn a_reader_learns_which_choices_named_the_transaction() {
    let mut one = NamedTransaction {
        block: "A+1",
        sha256: [26; 32],
        replaced: None,
    };
    let digest = "1a".repeat(32);
    assert_eq!(
        one.lines().join("\n"),
        format!("A+1 carries the transaction\n  {digest}\n  The present choices name it.")
    );
    one.replaced = Some(2);
    let text = one.lines().join("\n");
    assert!(text.contains(&digest) && text.contains("Number 2 of the chain"));
    assert!(text.contains("a certified old block is finished"));
    assert!(!text.contains("The present choices name it."));
}
