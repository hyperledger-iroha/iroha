//! Synthetic originals, consents and target Worlds.
use super::super::{
    Choices,
    consent::{
        contracts,
        tests::{
            CURRENT, Seat, address, bound, flooded, program, row, source, table as rows_of,
            unpublished,
        },
    },
    lists::tests::{address as account, groups_of, known},
    same_lists,
};
use super::*;
use iroha_core::smartcontracts::isi::triggers::set::ExecutableRef;
use iroha_data_model::transaction::executable::ContractInvocation;
use iroha_model_base::topology::DataSpaceId;

fn artifact(byte: u8) -> ContractArtifactId {
    ContractArtifactId::new(DataSpaceId::UNIVERSAL, contract_code_hash(&program(byte)))
}

/// The manifest row that the target holds for one program. The images carry the exact
/// signature of their author, as the consent record provides it.
fn installed_manifest(case: &Case, byte: u8) -> String {
    let (valid, _) = consent::verified(&case.seat.local(), &case.consents).unwrap();
    let hash = artifact(byte).code_hash;
    let mut found = valid.values();
    let found = found.find(|found| found.replacement.target.code_hash == hash);
    let manifest = found.map_or_else(
        || {
            let supplied =
                consent::verified(&Seat::new().local(), &Seat::new().record_without(&[]));
            let (all, _) = supplied.unwrap();
            let mut all = all.into_values();
            all.find(|found| found.replacement.target.code_hash == hash)
                .map(|found| found.manifest)
        },
        |found| Some(found.manifest.clone()),
    );
    manifest.map_or_else(
        || "{}".to_owned(),
        |manifest| json::to_json(&manifest).unwrap(),
    )
}

/// A target World with these programs and these address holders.
fn target(case: &Case, codes: &[u8], instances: &[(u64, u8)]) -> String {
    let manifests = rows_of(
        codes
            .iter()
            .map(|byte| (*byte, installed_manifest(case, *byte))),
    );
    let codes = rows_of(
        codes
            .iter()
            .map(|byte| (*byte, json::to_json(&program(*byte)).unwrap())),
    );
    let instances: Vec<_> = instances
        .iter()
        .map(|(nonce, byte)| {
            let hash = json::to_json(&artifact(*byte).code_hash).unwrap();
            format!(r#""{}":{hash}"#, address(*nonce))
        })
        .collect();
    format!(
        r#"{{"contract_code":{codes},"contract_manifests":{manifests},"contract_instances":{{"revert":{{}},"blocks":{{{}}}}}}}"#,
        instances.join(",")
    )
}

/// One seat, the source text it derives from and the record of the consents.
struct Case {
    seat: Seat,
    source: String,
    consents: Vec<u8>,
}

impl Case {
    fn new(absent: &[u8]) -> Self {
        Self::with(Seat::new(), absent)
    }

    fn with(seat: Seat, absent: &[u8]) -> Self {
        let consents = seat.record_without(absent);
        Self {
            seat,
            source: source(&bound()),
            consents,
        }
    }

    fn local(&self) -> Local<'_> {
        Local {
            consent: self.seat.local(),
            source: &self.source,
        }
    }

    fn table(&self) -> Table {
        let (valid, _) = consent::verified(&self.seat.local(), &self.consents).unwrap();
        propose(&self.seat.donor, &self.seat.contracts, &valid)
    }

    /// The default decisions of this seat.
    fn decided(&self) -> Decided {
        let (consents, _) = consent::verified(&self.seat.local(), &self.consents).unwrap();
        Decided {
            table: self.table(),
            consents,
            sha256: [0; 32],
        }
    }

    fn verify(&self, table: &Table, target: &str) -> Result<[u8; 32]> {
        let retained = norito::encode_canonical(&retain(&self.source, table)?)?;
        self.verify_with(table, &retained, target)
    }

    fn verify_with(&self, table: &Table, retained: &[u8], target: &str) -> Result<[u8; 32]> {
        verify(
            &self.local(),
            &self.consents,
            &norito::encode_canonical(table)?,
            retained,
            &parts(target).unwrap(),
        )
        .map(|decided| decided.sha256)
    }

    fn refusal(&self, table: &Table, target: &str) -> String {
        self.verify(table, target).unwrap_err().to_string()
    }
}

fn find(table: &mut Table, byte: u8) -> &mut Row {
    let original = artifact(byte);
    table
        .rows
        .iter_mut()
        .find(|row| row.original == original)
        .unwrap()
}

/// The state after the upgrade if every author supplied an image.
const RUNNING: (&[u8], &[(u64, u8)]) = (&[21, 23], &[(1, 21), (2, 21), (3, 23)]);
/// The same if the author of original 13 is absent.
const MIXED: (&[u8], &[(u64, u8)]) = (&[13, 21], &[(1, 21), (2, 21), (3, 13)]);
/// The same if every author is absent.
const REFUSED: (&[u8], &[(u64, u8)]) = (&[11, 12, 13], &[(1, 11), (2, 12), (3, 13)]);

fn supply(table: &mut Table, byte: u8) -> &mut Supply {
    let Disposition::AuthorSupplied(new) = &mut find(table, byte).disposition else {
        panic!("expected a supplied image");
    };
    new
}

#[test]
fn the_cut_needs_no_author_and_runs_only_supplied_images() {
    let world =
        |case: &Case, (codes, instances): (&[u8], &[(u64, u8)])| target(case, codes, instances);
    // Everybody consented. Originals 11 and 12 share image 21.
    let all = Case::new(&[]);
    let table = all.table();
    let digest = all.verify(&table, &world(&all, RUNNING)).unwrap();
    assert_eq!(digest, sha(&norito::encode_canonical(&table).unwrap()));

    // Nobody consented. Every contract keeps its program and address.
    let none = Case::new(&[11, 12, 13]);
    let table = none.table();
    none.verify(&table, &world(&none, REFUSED)).unwrap();
    assert!(none.verify(&table, &world(&none, RUNNING)).is_err());

    // One author is absent.
    let two = Case::new(&[13]);
    let table = two.table();
    two.verify(&table, &world(&two, MIXED)).unwrap();
    assert!(two.verify(&table, &world(&two, RUNNING)).is_err());

    // The validators may refuse calls although the author consented.
    let mut held = all.table();
    find(&mut held, 13).disposition = Disposition::RetainedBoundRefused;
    all.verify(&held, &world(&all, MIXED)).unwrap();

    // The retained file holds every original, also where an image replaces it.
    assert_eq!(retain(&all.source, &all.table()).unwrap().len(), 3);
}

#[test]
fn a_table_must_cover_every_original_once_with_an_allowed_treatment() {
    let case = Case::new(&[13]);
    let world = target(&case, MIXED.0, MIXED.1);
    let good = case.table();
    case.verify(&good, &world).unwrap();

    let mut omitted = good.clone();
    omitted.rows.remove(1);
    let mut repeated = good.clone();
    repeated.rows.insert(1, good.rows[1].clone());
    let mut replaced = good.clone();
    replaced.rows[1] = good.rows[0].clone();
    let mut reordered = good.clone();
    reordered.rows.swap(0, 1);
    for table in [omitted, repeated, replaced, reordered] {
        let refusal = case.refusal(&table, &world);
        assert!(refusal.contains("omit, repeat or invent"), "{refusal}");
    }

    // An image without a consent, another image, or another consent.
    let mut unsigned = good.clone();
    let borrowed = find(&mut unsigned, 11).disposition.clone();
    find(&mut unsigned, 13).disposition = borrowed;
    let mut other = good.clone();
    supply(&mut other, 11).replacement.target = artifact(23);
    let mut resized = good.clone();
    supply(&mut resized, 11).replacement.bytes += 1;
    let mut message = good.clone();
    supply(&mut message, 11).consent_sha256[0] ^= 1;
    for table in [unsigned, other, resized, message] {
        let refusal = case.refusal(&table, &world);
        assert!(refusal.contains("no verified author consent"), "{refusal}");
    }

    // A contract in use is never treated as unused.
    for byte in [11, 13] {
        let mut hidden = good.clone();
        find(&mut hidden, byte).disposition = Disposition::RetainedUnbound;
        assert!(case.refusal(&hidden, &world).contains("still uses"));
    }
    // Every other field must reproduce from the source.
    let changes: [fn(&mut Table); 8] = [
        |table| table.network[0] ^= 1,
        |table| table.source_height += 1,
        |table| table.source_block[0] ^= 1,
        |table| table.source_snapshot_sha256[0] ^= 1,
        |table| table.rows[0].bindings[0].revision += 1,
        |table| table.rows[0].program.code_sha256[0] ^= 1,
        |table| table.rows[0].program.executes ^= true,
        |table| table.rows[0].program.author = None,
    ];
    for change in changes {
        let mut table = good.clone();
        change(&mut table);
        assert!(case.verify(&table, &world).is_err());
    }
}

#[test]
fn an_unused_original_is_kept_exactly_and_never_runs() {
    let mut case = Case::new(&[11, 12, 13]);
    case.source = source(&[row(1, 11)]);
    case.seat.contracts = contracts(&case.source).unwrap();
    let table = case.table();
    let retained = retain(&case.source, &table).unwrap();
    assert_eq!(retained.len(), 3);
    assert!(retained.iter().any(|row| row.code == program(12)));
    let attempt = |table: &Table, retained: &[Retained], codes: &[u8]| {
        let retained = norito::encode_canonical(&retained.to_vec()).unwrap();
        case.verify_with(table, &retained, &target(&case, codes, &[(1, 11)]))
    };
    // The target may or may not carry an unused original. It must carry a used one.
    attempt(&table, &retained, &[11]).unwrap();
    attempt(&table, &retained, &[11, 12, 13]).unwrap();
    assert!(attempt(&table, &retained, &[12, 13]).is_err());

    // One changed byte in the kept program or its manifest row is refused.
    let changes: [fn(&mut Retained); 2] =
        [|row| row.code[0] ^= 1, |row| row.manifest_row.push(' ')];
    for change in changes {
        let mut changed = retained.clone();
        change(&mut changed[1]);
        assert!(attempt(&table, &changed, &[11]).is_err());
    }
    assert!(attempt(&table, &retained[..2], &[11]).is_err());

    // An unused program is neither a refused contract nor a place for an image.
    let mut wrong = table.clone();
    let unused = wrong.rows.iter_mut().find(|row| row.bindings.is_empty());
    unused.unwrap().disposition = Disposition::RetainedBoundRefused;
    assert!(attempt(&wrong, &retained, &[11]).is_err());
}

/// Finding 43. Any account of the old network could store a program without a manifest. It gets no
/// decision, and it is not in the converted State.
#[test]
fn a_program_without_a_manifest_gets_no_decision_and_no_place_in_the_new_state() {
    let good = Case::new(&[]);
    let mut case = Case::new(&[]);
    case.source = unpublished(&case.source, 44);
    case.seat.contracts = contracts(&case.source).unwrap();
    let table = case.table();
    assert_eq!(table, good.table());
    let retained = retain(&case.source, &table).unwrap();
    assert_eq!(retained, retain(&good.source, &table).unwrap());
    let world = |codes: &[u8]| target(&case, codes, RUNNING.1);
    case.verify(&table, &world(RUNNING.0)).unwrap();
    let refusal = case.refusal(&table, &world(&[21, 23, 44]));
    assert!(refusal.contains("nobody approved"), "{refusal}");
}

/// Finding 45. Strangers can store more programs and bind more addresses than a record has fields.
#[test]
fn long_tables_of_programs_and_addresses_do_not_stop_the_decisions() {
    let more = (4..1_100).map(|nonce| row(nonce, 13));
    let rows: Vec<_> = bound().into_iter().chain(more).collect();
    let source = flooded(&source(&rows));
    let mut seat = Seat::new();
    seat.contracts = contracts(&source).unwrap();
    let mut case = Case::with(seat, &[]);
    case.source = source;
    let table = case.table();
    assert_eq!(table.rows.len(), Case::new(&[]).table().rows.len());
    let more = (4..1_100).map(|nonce| (nonce, 23));
    let running: Vec<_> = RUNNING.1.iter().copied().chain(more).collect();
    case.verify(&table, &target(&case, RUNNING.0, &running))
        .unwrap();
    let refusal = case.refusal(&table, &target(&case, RUNNING.0, &running[..1_098]));
    assert!(refusal.contains("lost or gained"), "{refusal}");
}

#[test]
fn the_target_holds_only_approved_programs_and_addresses() {
    let case = Case::new(&[]);
    let table = case.table();
    let world = |codes: &[u8], instances: &[(u64, u8)]| target(&case, codes, instances);
    let good = world(RUNNING.0, RUNNING.1);
    case.verify(&table, &good).unwrap();
    for (world, reason) in [
        (world(&[21, 23, 44], RUNNING.1), "nobody approved"),
        (world(&[13, 21, 23], RUNNING.1), "nobody approved"),
        (world(&[21], RUNNING.1), "missing replacement"),
        (world(&[21, 23], &RUNNING.1[..2]), "lost or gained"),
        (
            world(&[21, 23], &[(1, 21), (2, 21), (3, 23), (4, 23)]),
            "lost or gained",
        ),
        (
            world(&[21, 23], &[(1, 21), (2, 21), (4, 23)]),
            "another program",
        ),
        (
            world(&[21, 23], &[(1, 21), (2, 23), (3, 23)]),
            "another program",
        ),
    ] {
        let refusal = case.refusal(&table, &world);
        assert!(refusal.contains(reason), "{refusal}");
    }
    // Another program or manifest under the approved name.
    let json = |byte| json::to_json(&program(byte)).unwrap();
    let code = good.replace(&json(23), &json(25));
    let manifest = good.replace(
        "\"compiler_fingerprint\":\"",
        "\"compiler_fingerprint\":\"x",
    );
    for (changed, reason) in [(code, "image differs"), (manifest, "manifest differs")] {
        assert_ne!(changed, good);
        let refusal = case.refusal(&table, &changed);
        assert!(refusal.contains(reason), "{refusal}");
    }
    // An image that the author withdrew before the cut.
    let mut withdrawn = Case::new(&[]);
    withdrawn.seat.supplied.clear();
    assert!(withdrawn.verify(&table, &good).is_err());
}

/// Source triggers: a data trigger of address 3 and a by-call trigger of address 1.
fn triggers() -> String {
    named_triggers(["watch", "approve"], "restore")
}

/// The same with these names and this entry point. The account of seed 5 owns the data trigger,
/// and the one of seed 6 the other trigger.
fn named_triggers([watch, approve]: [&str; 2], entrypoint: &str) -> String {
    let none = r#"{"revert":{},"blocks":{}}"#;
    let store = |id: &str, owner: u8, nonce: u64, byte: u8| {
        let owner = account(owner);
        let run = ExecutableRef::ContractCall(ContractInvocation {
            contract_address: address(nonce),
            expected_code_hash: artifact(byte).code_hash,
            entrypoint: entrypoint.to_owned(),
            arguments: None,
        });
        let run = json::to_json(&run).unwrap();
        let id = json::to_json(&id.to_owned()).unwrap();
        format!(
            r#"{{"revert":{{}},"blocks":{{{id}:{{"authority":"{owner}","executable":{run},"metadata":{{}}}}}}}}"#
        )
    };
    format!(
        r#"{{"data_triggers":{},"pipeline_triggers":{none},"time_triggers":{none},"by_call_triggers":{},"ids":{none},"contracts":{none}}}"#,
        store(watch, 5, 3, 13),
        store(approve, 6, 1, 11)
    )
}

/// Sponsor rules of the program `retail`: revision 2 is active and names the programs of
/// the addresses 1 and 3. Revision 1 is retired.
fn sponsors(effect: &str) -> String {
    let named = |nonce: u64, byte: u8| {
        format!(
            r#"{{"kind":"contract_call","value":{{"contract_address":"{}","code_hash":{}}}}}"#,
            address(nonce),
            json::to_json(&artifact(byte).code_hash).unwrap()
        )
    };
    let revision = |number: u64| {
        format!(
            r#""r{number}":{{"program_id":{{"sponsor":"payer","name":"retail"}},"revision":{number},"rules":[{{"effect":{{"effect":"{effect}"}},"selectors":[{},{}]}}]}}"#,
            named(1, 11),
            named(3, 13)
        )
    };
    format!(
        r#""fee_sponsor_programs":{{"revert":{{}},"blocks":{{"retail":{{"id":{{"sponsor":"payer","name":"retail"}},"active_revision":2}}}}}},"fee_sponsor_program_revisions":{{"revert":{{}},"blocks":{{{},{}}}}}"#,
        revision(1),
        revision(2)
    )
}

/// An old State with these triggers and sponsor rules.
fn effects(triggers: &str, sponsors: &str) -> String {
    format!(r#"{{"world":{{"triggers":{triggers},{sponsors}}}}}"#)
}

/// One trigger and one sponsor rule, from an image that the author of original 11 supplied, for a
/// complete page.
pub(in super::super) fn example() -> Treatment {
    let decided = Case::with(Seat::current(), &[]).decided();
    let source = effects(&triggers(), &sponsors("allow"));
    let outcomes = decided.outcomes().unwrap();
    decided
        .treatment(&source, &outcomes, &BTreeSet::new())
        .unwrap()
}

#[test]
fn the_validators_see_every_sponsor_rule_that_a_supplied_image_ends() {
    let see = |case: &Case, effect: &str| {
        let source = effects(&triggers(), &sponsors(effect));
        let decided = case.decided();
        decided.treatment(&source, &decided.outcomes().unwrap(), &BTreeSet::new())
    };
    // Without an image every rule still names its program.
    let seen = see(&Case::new(&[11, 12, 13]), "allow").unwrap();
    assert_eq!(seen.stopped_sponsorships.signed().count, 0);
    let supplied = Case::with(Seat::current(), &[]);
    for (effect, words) in [
        ("allow", "sponsored calls stop"),
        ("deny", "the denial ends"),
    ] {
        let words = format!("{words} until the sponsor publishes a new revision");
        let line = format!(
            "address={} sponsor=payer program=retail revision=2 rule={effect} effect={words}",
            address(1)
        );
        let group =
            format!("    table=fee_sponsor_program_revisions rows=1 owners=1 reason=\"{words}\"");
        let ended = see(&supplied, effect).unwrap().stopped_sponsorships;
        assert_eq!(ended.lines().collect::<Vec<_>>(), [&line]);
        assert_eq!(ended.file().1, (line + "\n").as_bytes());
        assert_eq!(groups_of(&ended), [group]);
    }
    assert!(see(&supplied, "other").is_err());
}

#[test]
fn the_validators_see_every_trigger_that_a_refused_contract_blocks() {
    let source = effects(&triggers(), &sponsors("allow"));
    let treat = |case: &Case| {
        let decided = case.decided();
        let outcomes = decided.outcomes().unwrap();
        let seen = decided.treatment(&source, &outcomes, &BTreeSet::new());
        (seen.unwrap(), outcomes)
    };
    let watch = format!(
        "address={} trigger=watch owner={} store=data_triggers entrypoint=restore effect=every transaction that fires it is refused, for example a debit of a watched account",
        address(3),
        account(5)
    );
    let approve = format!(
        "address={} trigger=approve owner={} store=by_call_triggers entrypoint=restore effect=every call through it is refused",
        address(1),
        account(6)
    );

    // No author supplied an image. Both triggers call a refused program.
    let (seen, outcomes) = treat(&Case::new(&[11, 12, 13]));
    assert_eq!(seen.counts, "originals=3 unused=0 refused=3 supplied=0");
    let mut both = [watch.as_str(), approve.as_str()];
    both.sort_unstable();
    assert_eq!(seen.refused_triggers.lines().collect::<Vec<_>>(), both);
    // Another account with a permission for it could register the trigger in the name of a
    // validator. So the validator reads his row, and that somebody else could write it.
    let page = seen.refused_triggers.page(&known(&[&account(5)]));
    assert!(page.contains(&format!("    {watch} (named by somebody else)")));
    assert!(seen.supplied.is_empty());
    assert!(!page.iter().any(|line| line.contains("trigger=approve")));
    let refused = |outcome: &Outcome| *outcome == Outcome::RetainedBoundRefused;
    assert!(outcomes.values().all(refused));

    // With an admissible image for original 11, only the trigger of address 3 is blocked.
    let (seen, outcomes) = treat(&Case::with(Seat::current(), &[]));
    assert_eq!(seen.counts, "originals=3 unused=0 refused=2 supplied=1");
    assert_eq!(seen.refused_triggers.lines().collect::<Vec<_>>(), [&watch]);
    let supplied = &outcomes[&artifact(11)];
    assert!(matches!(supplied, Outcome::AuthorSupplied(_)));
    assert_eq!(seen.supplied, BTreeSet::from([address(1).to_string()]));

    // An unused program blocks nothing.
    let mut case = Case::new(&[11, 12, 13]);
    case.source = self::source(&[row(1, 11)]);
    case.seat.contracts = contracts(&case.source).unwrap();
    let (seen, _) = treat(&case);
    assert_eq!(seen.counts, "originals=3 unused=2 refused=1 supplied=0");
    assert_eq!(
        seen.refused_triggers.lines().collect::<Vec<_>>(),
        [&approve]
    );
}

/// Ruling 72. The new State does not hold a trigger that stays in the archive, so the choices
/// must not name it. The store counts too, because two stores can have the same name.
#[test]
fn a_trigger_that_stays_in_the_archive_is_not_among_the_refused_ones() {
    let source = effects(&triggers(), &sponsors("allow"));
    let decided = Case::new(&[11, 12, 13]).decided();
    let outcomes = decided.outcomes().unwrap();
    let left = |archived: &[&str]| {
        let archived = archived.iter().map(|name| (*name).to_owned()).collect();
        let [refused, _] = signed_lists(&source, &outcomes, &archived).unwrap();
        let seen = decided.treatment(&source, &outcomes, &archived).unwrap();
        assert_eq!(seen.refused_triggers.signed(), refused.signed());
        let (mut choices, _) = super::super::tests::example();
        choices.refused_triggers = refused.signed();
        choices.stopped_sponsorships = seen.stopped_sponsorships.signed();
        let same = |archived: &BTreeSet<String>| {
            same_lists(&source, &outcomes, &choices, archived).is_ok()
        };
        assert!(same(&archived));
        assert_eq!(same(&BTreeSet::new()), refused.signed().count == 2);
        let named = |name: &str| refused.lines().any(|line| line.contains(name));
        ["trigger=watch ", "trigger=approve "].map(named)
    };
    assert_eq!(left(&[]), [true, true]);
    assert_eq!(left(&["data_triggers/watch"]), [false, true]);
    assert_eq!(left(&["time_triggers/watch", "watch"]), [true, true]);
    let both = ["by_call_triggers/approve", "data_triggers/watch"];
    assert_eq!(left(&both), [false, false]);
}

/// Ruling 57. The signed choices have only the number and the digest of these rows. Every seat
/// makes the rows again from its own State, and refuses choices with other ones.
#[test]
fn another_list_on_one_seat_gives_other_choices_and_is_refused() {
    let decided = Case::with(Seat::current(), &[]).decided();
    let outcomes = decided.outcomes().unwrap();
    let own = effects(&triggers(), &sponsors("allow"));
    let chosen = |source: &str| {
        let made = decided.treatment(source, &outcomes, &BTreeSet::new());
        let made = made.unwrap();
        let (mut choices, _) = super::super::tests::example();
        choices.refused_triggers = made.refused_triggers.signed();
        choices.stopped_sponsorships = made.stopped_sponsorships.signed();
        choices
    };
    let none = BTreeSet::new();
    let same = |source: &str, choices: &Choices| same_lists(source, &outcomes, choices, &none);
    let choices = chosen(&own);
    same(&own, &choices).unwrap();
    let message = choices.signing_bytes().unwrap();

    // One more letter in the name of one trigger, one more trigger, or another sponsor rule.
    let renamed = effects(
        &named_triggers(["watch2", "approve"], "restore"),
        &sponsors("allow"),
    );
    let two = {
        let one = triggers();
        let start = one.find(r#""watch":"#).unwrap();
        let end = one.find(r#"}},"pipeline_triggers""#).unwrap();
        let row = &one[start..end];
        let both = format!("{row},{}", row.replace(r#""watch""#, r#""wave""#));
        one.replacen(row, &both, 1)
    };
    let longer = effects(&two, &sponsors("allow"));
    let denied = effects(&triggers(), &sponsors("deny"));
    for (source, count) in [(renamed, 1), (longer, 2), (denied, 1)] {
        let theirs = chosen(&source);
        assert_eq!(theirs.refused_triggers.count, count);
        // The four seats sign another object then, so their signatures do not fit together.
        assert_ne!(theirs.signing_bytes().unwrap(), message);
        same(&source, &theirs).unwrap();
        for (source, choices) in [(&own, &theirs), (&source, &choices)] {
            let said = same(source, choices).unwrap_err().to_string();
            assert!(said.contains("another list than this seat makes"), "{said}");
        }
    }
    // Each of the four numbers counts alone.
    let changes: [fn(&mut Choices); 4] = [
        |choices| choices.refused_triggers.count += 1,
        |choices| choices.refused_triggers.sha256[0] ^= 1,
        |choices| choices.stopped_sponsorships.count += 1,
        |choices| choices.stopped_sponsorships.sha256[0] ^= 1,
    ];
    for change in changes {
        let mut choices = choices.clone();
        change(&mut choices);
        assert!(same(&own, &choices).is_err());
    }
    // A State without one of the three tables gives no list, and never an empty one.
    for table in [
        "triggers",
        "fee_sponsor_programs",
        "fee_sponsor_program_revisions",
    ] {
        let without = own.replacen(&format!("\"{table}\":"), "\"other\":", 1);
        assert_ne!(without, own);
        assert!(same(&without, &choices).is_err(), "{table}");
    }
}

/// Every account of the old network could register a trigger or a sponsor program under any
/// name, up to the freeze. After it nobody can remove one. So no name may stop the choices.
#[test]
fn no_name_of_a_trigger_or_a_program_can_stop_the_choices() {
    let long = "\u{1f600}".repeat(5_000);
    for (names, entrypoint, program, shown) in [
        // An accent, and the same word with two signs.
        (
            ["caf\u{e9}", "cafe\u{301}"],
            "restore",
            "\u{e9}t\u{e9}",
            ["trigger=caf<U+00E9> ", "trigger=cafe<U+0301> "],
        ),
        // A sign that turns the writing direction, and the same name without it.
        (
            ["pay\u{202e}kcab", "paykcab"],
            "re\u{200b}store",
            "re\u{2067}tail",
            ["trigger=pay<U+202E>kcab ", "trigger=paykcab "],
        ),
        // Japanese, and a name that imitates the written number of a sign.
        (
            ["\u{7530}", "<U+7530>"],
            "x effect=none",
            "a\nb",
            ["trigger=<U+7530> ", "trigger=<U+003C>U+7530> "],
        ),
        // Two signs that JSON itself writes in another way.
        (
            ["a\"b", "a\\b"],
            "restore",
            "\"",
            ["trigger=a\"b ", "trigger=a\\b "],
        ),
        // Longer than any name can be.
        (
            [long.as_str(), "x"],
            long.as_str(),
            long.as_str(),
            ["trigger=<U+1F600><U+1F600>", "trigger=x "],
        ),
    ] {
        let program = json::to_json(&program.to_owned()).unwrap();
        let source = effects(
            &named_triggers(names, entrypoint),
            &sponsors("allow").replace(r#""name":"retail""#, &format!(r#""name":{program}"#)),
        );
        // Without an image both triggers call a refused program. With one, the rule ends.
        let refused = Case::new(&[11, 12, 13]).decided();
        let none = BTreeSet::new();
        let refused = refused.treatment(&source, &refused.outcomes().unwrap(), &none);
        let refused = refused.unwrap().refused_triggers;
        let ended = Case::with(Seat::current(), &[]).decided();
        let ended = ended.treatment(&source, &ended.outcomes().unwrap(), &none);
        let ended = ended.unwrap().stopped_sponsorships;
        assert_eq!((refused.signed().count, ended.signed().count), (2, 1));
        for shown in shown {
            let found = refused.lines().filter(|line| line.contains(shown));
            assert_eq!(found.count(), 1, "{shown}");
        }
        // The reason of a row is one of the fixed texts, so no name makes the page longer.
        let effect = |words: &str, table: &str| {
            format!("    table={table} rows=1 owners=1 reason=\"{words}\"")
        };
        assert_eq!(
            groups_of(&refused),
            [
                effect("every call through it is refused", "by_call_triggers"),
                effect(
                    "every transaction that fires it is refused, for example a debit of a watched \
                     account",
                    "data_triggers"
                ),
            ]
        );
        let stops = "sponsored calls stop until the sponsor publishes a new revision";
        let stops = effect(stops, "fee_sponsor_program_revisions");
        assert_eq!(groups_of(&ended), [stops]);
        // Each value stands behind its own word, and nothing in a name adds another one.
        for line in refused.lines() {
            assert_eq!(line.matches(" effect=").count(), 1, "{line}");
            assert_eq!(line.matches(" entrypoint=").count(), 1, "{line}");
        }
        assert!(
            ended
                .lines()
                .all(|line| line.contains(" sponsor=payer program="))
        );
        let (mut choices, _) = super::super::tests::example();
        let usual = choices.signing_bytes().unwrap();
        choices.refused_triggers = refused.signed();
        choices.stopped_sponsorships = ended.signed();
        // Nobody outside can make the signed object longer.
        assert_eq!(choices.signing_bytes().unwrap().len(), usual.len());
    }
}

/// A program starts with the address form of another network. A manifest of this network
/// must be read in the form of this one.
#[test]
fn a_manifest_that_names_an_account_is_read_in_the_form_of_this_network() {
    use iroha_data_model::account::{AccountId, address::ChainDiscriminantGuard};
    let key = iroha_crypto::KeyPair::from_seed(vec![63; 32], iroha_crypto::Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let case = Case::with(Seat::new().with_trigger_of(account), &[]);
    let world = {
        let _addresses = OriginalAddresses::enter();
        target(&case, RUNNING.0, RUNNING.1)
    };
    assert!(world.contains(r#""authority":"test"#));
    let _other_network = ChainDiscriminantGuard::enter(753);
    let manifests = parts(&world).unwrap();
    let manifests = rows(&manifests, "contract_manifests").unwrap();
    let foreign = |raw: &str| json::from_str::<ContractManifest>(raw).is_err();
    // Without the form of this network this manifest cannot be read. The other one can.
    assert_eq!(manifests.values().filter(|raw| foreign(raw)).count(), 1);
    case.verify(&case.table(), &world).unwrap();
}

#[test]
fn an_image_that_admission_refuses_never_becomes_a_decision() {
    // The synthetic image 23 is no real program.
    let refusal = Case::new(&[]).decided().outcomes().unwrap_err().to_string();
    assert!(refusal.contains("not admissible (1634"), "{refusal}");
    // A real program needs its author's signature on the exact manifest.
    let mut decided = Case::with(Seat::current(), &[]).decided();
    decided.outcomes().unwrap();
    let own = decided.consents.get_mut(&artifact(11)).unwrap();
    own.manifest.provenance = None;
    let refusal = decided.outcomes().unwrap_err().to_string();
    assert!(refusal.contains("not admissible (1635"), "{refusal}");
}

#[test]
fn this_release_would_run_a_current_program_but_no_original() {
    assert!(admissible(CURRENT));
    for byte in [11, 12, 13] {
        assert!(!admissible(&program(byte)));
    }
}
