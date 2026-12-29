use super::{fixture::*, *};
use iroha_data_model::kagemusha::KagemushaWalletPayoutKeyV1;
use iroha_model_base::topology::DataSpaceId;

/// The list as a seat would have it on file.
fn unsigned(rows: &[Remainder]) -> UnsignedList {
    UnsignedList(rows.to_vec())
}

impl World {
    fn judged(&self, accepted: &[Remainder]) -> Checked<Money> {
        let members = self.members();
        let list = unsigned(accepted);
        check(Tables::of(&members)?, Accepted::Unsigned(&list))
    }

    fn check(&self, accepted: &[Remainder]) -> Checked<Vec<Scheme>> {
        self.judged(accepted).map(|money| money.schemes)
    }

    fn code(&self) -> u32 {
        self.check(&[]).unwrap_err().code()
    }
}

#[cfg(unix)]
fn private_folder() -> (tempfile::TempDir, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    (folder, root)
}

#[test]
fn zero_in_every_scheme_passes() {
    let mut world = World::default();
    assert_eq!(world.check(&[]).unwrap(), Vec::new());
    let (first, second) = (world.register(1, 1, "Alpha"), world.register(2, 2, "Beta"));
    assert_eq!(world.check(&[]).unwrap().len(), 2);
    world.load(first, 1, 5_000);
    world.load(first, 2, 212);
    world.unload(first, 5_212);
    world.load(second, 3, 100);
    world.unload(second, 60);
    world.unload(second, 40);
    // The old release drops an empty balance. A written zero says the same.
    world.reserve(2, 2, "0");
    let money = world.judged(&[]).unwrap();
    assert!(money.schemes.iter().all(|row| row.open == 0));
    let text = lines(&money);
    assert_eq!(
        text[..3],
        [
            "Offline money      all of it is back on the ledger.",
            "  added up         schemes 2, loads 3, payouts 3",
            "  accepted         nothing",
        ]
    );
    assert_eq!(text.len(), 4);
}

#[test]
fn a_state_without_a_registered_scheme_is_not_reported_as_good_news() {
    let text = lines(&World::default().judged(&[]).unwrap()).join("\n");
    assert!(text.contains("NO OFFLINE SCHEME IS REGISTERED"), "{text}");
    assert!(text.contains("schemes 0, loads 0, payouts 0"), "{text}");
    assert!(!text.contains("back on the ledger"), "{text}");
}

#[test]
fn any_remainder_refuses_the_cut_and_names_scheme_wallets_and_amount() {
    let (world, alpha, beta) = open_world();
    let refusal = world.check(&[]).unwrap_err();
    assert_eq!(refusal.code(), 1711);
    let text = refusal.to_string();
    for ((scheme, asset), rest) in [
        (
            alpha,
            r#"name="Alpha" wallets=2 open=52.12 open_units=5212"#,
        ),
        (beta, r#"name="Beta" wallets=1 open=1 open_units=100"#),
    ] {
        let row = format!(
            "scheme={} asset={} {rest} accepted_units=0",
            hex::encode(scheme),
            hex::encode(asset)
        );
        assert!(text.contains(&row), "{row} is not in {text}");
    }
    // What a program prints when it ends with this error.
    assert_eq!(format!("{refusal:?}"), text);

    let mut world = World::default();
    let place = world.register(1, 1, "Alpha");
    world.load(place, 1, 5_000);
    world.unload(place, 4_999);
    world.reserve(1, 1, "0.01");
    let text = world.check(&[]).unwrap_err().to_string();
    assert!(text.contains("wallets=1 open=0.01 open_units=1 "), "{text}");
}

#[test]
fn only_the_exact_accepted_remainder_passes() {
    let (mut world, alpha, beta) = open_world();
    let exact = exact();
    let text = lines(&world.judged(&exact).unwrap()).join("\n");
    assert!(text.contains("NOT ALL IS BACK"), "{text}");
    assert!(
        text.contains("52.12 \"Alpha\" (5212 units), loaded through 2 wallets"),
        "{text}"
    );
    assert!(text.contains("schemes 2, loads 4, payouts 1"), "{text}");
    // One unit more or less, and one of two schemes.
    for wrong in [
        vec![remainder(alpha, 5_211), remainder(beta, 100)],
        vec![remainder(alpha, 5_213), remainder(beta, 100)],
        vec![remainder(alpha, 5_212)],
        vec![remainder(beta, 100)],
        // The right amounts under the other scheme.
        vec![remainder(alpha, 100), remainder(beta, 5_212)],
    ] {
        assert_eq!(world.check(&list(wrong)).unwrap_err().code(), 1711);
    }
    let foreign = (alpha.0, beta.1);
    let refusal = world.check(&[remainder(foreign, 5_212)]).unwrap_err();
    assert_eq!(refusal, Refusal::Unknown(remainder(foreign, 5_212)));

    // The money came back after the owner had accepted its loss: the list must be made again.
    world.unload(beta, 100);
    world.reserve(2, 2, "0");
    let text = world.check(&exact).unwrap_err().to_string();
    assert!(text.contains("open_units=0 accepted_units=100"), "{text}");
    assert!(world.check(&[remainder(alpha, 5_212)]).is_ok());
}

#[test]
fn a_reserve_that_differs_from_loads_minus_payouts_refuses() {
    let (mut world, alpha, _) = open_world();
    for (balance, reserve, words) in [
        ("52.11", 5_211, "holds 0.01 \"Alpha\" (1 units) LESS than"),
        ("52.13", 5_213, "holds 0.01 \"Alpha\" (1 units) MORE than"),
        ("0", 0, "holds 52.12 \"Alpha\" (5212 units) LESS than"),
    ] {
        world.reserve(1, 1, balance);
        let refusal = world.check(&[]).unwrap_err();
        let text = refusal.to_string();
        let Refusal::Unbalanced {
            rows,
            loaded,
            paid,
            reserve: held,
        } = refusal
        else {
            panic!("{text}");
        };
        // Only the scheme with the wrong books is named.
        let named: Vec<_> = rows.iter().map(|row| (row.scheme, row.asset)).collect();
        assert_eq!(named, [alpha]);
        assert_eq!((loaded, paid, held), (10_001, 4_789, reserve));
        // The operator reads the direction, the name, the wallets and the amounts.
        let row = format!(
            "scheme={} asset={} name=\"Alpha\" wallets=2 loaded=100.01 reserve={balance}",
            hex::encode(alpha.0),
            hex::encode(alpha.1)
        );
        for part in [words, row.as_str(), "loaded_units=10001 paid_units=4789"] {
            assert!(text.contains(part), "{part} is not in {text}");
        }
        // An accepted amount does not repair the books.
        let accepted = [remainder(alpha, reserve.max(1))];
        assert_eq!(world.check(&accepted).unwrap_err().code(), 1710);
    }
    world.reserve(1, 1, "52.121");
    assert_eq!(world.code(), 1709);

    // Loads and payouts agree, but the account still holds money.
    let mut world = World::default();
    let place = world.register(1, 1, "Alpha");
    world.load(place, 1, 100);
    world.unload(place, 100);
    assert!(world.check(&[]).is_ok());
    world.reserve(1, 1, "0.01");
    assert_eq!(world.code(), 1710);
    // More was paid out than ever loaded.
    world.reserve(1, 1, "0");
    world.unload(place, 1);
    assert_eq!(world.code(), 1710);
    let text = world.check(&[]).unwrap_err().to_string();
    assert!(text.contains("ever loaded, by 0.01 \"Alpha\""), "{text}");
}

#[test]
fn one_scheme_cannot_pay_for_another() {
    let mut world = World::default();
    let (first, second) = (world.register(1, 1, "Alpha"), world.register(2, 2, "Beta"));
    world.load(first, 1, 100);
    world.load(second, 2, 150);
    // 50 too much here, 50 still open there. The sum over both is 0.
    world.unload(first, 150);
    world.unload(second, 100);
    assert_eq!(world.code(), 1710);
    world.reserve(2, 2, "0.5");
    let text = world.check(&[]).unwrap_err().to_string();
    assert!(text.starts_with("offline_money_refused=1710"), "{text}");
    assert!(text.contains("ever loaded, by 0.5 \"Alpha\""), "{text}");
    assert!(!text.contains("Beta"), "{text}");
    // An accepted amount for the second scheme does not help the first.
    let accepted = [remainder(second, 50)];
    assert_eq!(world.check(&accepted).unwrap_err().code(), 1710);
}

#[test]
fn rows_that_hold_no_money_are_not_counted() {
    let expected = open_world().0.check(&exact()).unwrap();
    let (mut all, alpha, _) = open_world();
    // The last step of a withdrawal in parts, kind 18, repeats the row of its withdrawal.
    let copy = KagemushaWalletPayoutRecordV1 {
        key: KagemushaWalletPayoutKeyV1::Unload([4; 32]),
        source: [6; 32],
        amount: 4_789,
        transaction: [3; 32],
    };
    for kind in [2].into_iter().chain(6..=11).chain(14..=18) {
        let (mut world, ..) = open_world();
        for world in [&mut world, &mut all] {
            world.insert(Key::from_parts(kind, alpha.0, [kind; 32], [0; 32]), &copy);
        }
        assert_eq!(world.check(&exact()).unwrap(), expected, "row kind {kind}");
        assert_eq!(world.code(), 1711, "row kind {kind}");
    }
    assert_eq!(all.check(&exact()).unwrap(), expected);
}

#[test]
fn a_reserve_inside_a_data_space_is_read_from_its_own_bucket() {
    let mut world = World::default();
    let mut row = registration(1, 1);
    row.balance_scope = AssetBalanceScope::Dataspace(DataSpaceId::new(7));
    let place = world.enter(&row, "Alpha");
    world.load(place, 1, 100);
    // The same account also holds an ordinary balance, and one in another data space.
    world.reserve(1, 1, "1");
    world.reserve_in(1, 1, "#dataspace:8", "1");
    assert_eq!(world.code(), 1710);
    world.reserve_in(1, 1, "#dataspace:7", "1");
    assert_eq!(world.code(), 1711);
    assert!(world.check(&[remainder(place, 100)]).is_ok());
}

#[test]
fn sums_that_do_not_fit_refuse() {
    let start = || {
        let mut world = World::default();
        let place = world.register(1, 1, "Alpha");
        (world, place)
    };
    let (mut world, place) = start();
    world.load(place, 1, u128::MAX);
    assert_eq!(world.code(), 1710);
    world.load(place, 1, 1);
    assert_eq!(world.code(), 1709);
    let (mut world, place) = start();
    world.unload(place, u128::MAX);
    assert_eq!(world.code(), 1710);
    world.unload(place, 1);
    assert_eq!(world.code(), 1709);
    // The largest balance that fits, one unit more, and one that only fits before scaling.
    let most = format!("{}.55", u128::MAX / 100);
    for (balance, code) in [
        (most.clone(), 1710),
        (format!("{}.56", u128::MAX / 100), 1709),
        (u128::MAX.to_string(), 1709),
    ] {
        let (mut world, _) = start();
        world.reserve(1, 1, &balance);
        assert_eq!(world.code(), code, "{balance}");
    }
    // Two reserves of one scheme.
    let (mut world, _) = start();
    world.register(1, 2, "Beta");
    world.reserve(1, 1, &most);
    world.reserve(1, 2, "0.01");
    assert_eq!(world.code(), 1709);
}

#[test]
fn a_claimed_fee_counts_as_paid_out_and_an_online_charge_does_not_count() {
    let mut world = World::default();
    let place = world.register(1, 1, "Alpha");
    // Each load of the fixture also has an online charge of 7, which never enters the reserve.
    world.load(place, 1, 100);
    world.unload(place, 97);
    world.reserve(1, 1, "0.03");
    // A fee that a merchant earned offline and did not claim looks like any other open money.
    let text = world.check(&[]).unwrap_err().to_string();
    assert!(text.contains("open_units=3 "), "{text}");
    world.pay(place, KagemushaWalletPayoutKeyV1::Fee([9; 32]), 3);
    world.reserve(1, 1, "0");
    let schemes = world.check(&[]).unwrap();
    assert_eq!((schemes[0].loads, schemes[0].payouts), (1, 2));
    assert_eq!(schemes[0].loaded, 100);
}

#[test]
fn two_assets_of_one_scheme_are_told_apart_by_their_reserves() {
    let mut world = World::default();
    let (first, second) = (world.register(1, 1, "Alpha"), world.register(1, 2, "Beta"));
    assert_eq!(first.0, second.0);
    world.load(first, 1, 500);
    world.load(second, 2, 300);
    // The payout row names only the scheme. The first reserve paid it.
    world.unload(first, 500);
    world.reserve(1, 2, "3");
    let text = world.check(&[]).unwrap_err().to_string();
    assert!(text.contains(r#"name="Beta" wallets=1 open=3 "#), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
    assert!(world.check(&[remainder(second, 300)]).is_ok());
    assert_eq!(
        world.check(&[remainder(first, 300)]).unwrap_err().code(),
        1711
    );
    world.reserve(1, 1, "0.01");
    assert_eq!(world.code(), 1710);
}

#[test]
fn a_foreign_unknown_or_contradicting_row_refuses() {
    let zero = || {
        let mut world = World::default();
        let place = world.register(1, 1, "Alpha");
        let load = world.load(place, 1, 100);
        world.unload(place, 100);
        (world, place, load)
    };
    assert!(zero().0.check(&[]).is_ok());

    // Row kinds that the old release does not have. The new release has 19 to 23.
    for kind in [0, 12, 13, 19, 23, 200] {
        let (mut world, (scheme, asset), _) = zero();
        world.insert(Key::from_parts(kind, scheme, asset, [0; 32]), &1_u64);
        assert_eq!(world.code(), 1704, "row kind {kind}");
    }
    // A load whose amount, wallet or asset differs from its own receipt or key.
    let (mut world, (scheme, asset), mut load) = zero();
    let key = Key::from_parts(ISSUANCE, scheme, [1; 32], load.body.request_id);
    load.command.amount = 99;
    world.insert(key, &load);
    assert_eq!(world.code(), 1705);
    load.command.amount = 100;
    load.body.wallet_id = [8; 32];
    world.insert(key, &load);
    assert_eq!(world.code(), 1705);
    load.body.wallet_id = [1; 32];
    load.command.asset = [8; 32];
    load.body.asset_digest = [8; 32];
    world.insert(key, &load);
    assert_eq!(world.code(), 1706);
    // A payout under the key of another one, and one of an unregistered scheme.
    let payout = KagemushaWalletPayoutRecordV1 {
        key: KagemushaWalletPayoutKeyV1::Unload([5; 32]),
        source: [6; 32],
        amount: 1,
        transaction: [3; 32],
    };
    let (mut world, ..) = zero();
    world.insert(Key::from_parts(FEE, scheme, [5; 32], [0; 32]), &payout);
    assert_eq!(world.code(), 1705);
    let (mut world, ..) = zero();
    world.insert(payout.key.ledger_key([9; 32]), &payout);
    assert_eq!(world.code(), 1706);
    // A registration under another key, and one whose asset has no definition.
    let (mut world, ..) = zero();
    let other = Key::from_parts(REGISTRATION, [9; 32], asset, [0; 32]);
    world.insert(other, &registration(1, 1));
    assert_eq!(world.code(), 1705);
    let (mut world, ..) = zero();
    world.definitions.clear();
    assert_eq!(world.code(), 1707);
    // Bytes behind a row, and a key in another spelling.
    let (mut world, ..) = zero();
    world.ledger.values_mut().next().unwrap().push(0);
    assert_eq!(world.code(), 1703);
    let (mut world, ..) = zero();
    let (text, row) = world.ledger.pop_first().unwrap();
    world.ledger.insert(text.to_lowercase(), row);
    assert_eq!(world.code(), 1702);
}

#[test]
fn a_missing_or_malformed_table_refuses() {
    let (world, ..) = open_world();
    for name in ["kagemusha_wallet_ledger", "assets", "asset_definitions"] {
        let mut members = world.members();
        members.insert(name, Cow::Borrowed(r#"{"blocks":{}}"#));
        let refusal = check(Tables::of(&members).unwrap(), Accepted::Nothing).unwrap_err();
        assert_eq!(refusal, Refusal::Source(1701), "{name}");
        members.remove(name);
        assert_eq!(Tables::of(&members).err(), Some(Refusal::Source(1700)));
    }
}

#[test]
fn a_list_of_accepted_remainders_has_exactly_one_spelling() {
    let (world, alpha, _) = open_world();
    let rows = exact();
    let text = file(&rows);
    assert_eq!(parse(&text).unwrap().rows(), rows);
    assert!(parse("").unwrap().rows().is_empty());
    assert!(world.check(parse(&text).unwrap().rows()).is_ok());
    let line = spelled(&rows[0]);
    let start = line.rsplit_once(' ').unwrap().0;
    assert_eq!(parse(&format!("{line}\n")).unwrap().rows(), &rows[..1]);
    for wrong in [
        file(&[rows[1], rows[0]]),
        format!("{line}\n{line}\n"),
        format!("{line}\n\n"),
        format!(" {line}\n"),
        format!("{line} \n"),
        format!("{line}\r\n"),
        line.to_uppercase() + "\n",
        line.replace(' ', "\t") + "\n",
        file(&[remainder(alpha, 0)]),
        format!("{start} +1\n"),
        format!("{start} 01\n"),
        format!("{start} 1.00\n"),
        format!("{start}\n"),
        "\n".to_owned(),
        // The last line needs its line feed too.
        line.clone(),
        text.trim_end().to_owned(),
    ] {
        assert_eq!(parse(&wrong), Err(Refusal::List), "{wrong:?}");
    }
    // The same rule for a list that did not come from the text file.
    for wrong in [
        vec![rows[1], rows[0]],
        vec![rows[0], rows[0]],
        vec![remainder(alpha, 0)],
    ] {
        assert_eq!(world.check(&wrong), Err(Refusal::List));
    }
    let wire = norito::encode_canonical(&rows).unwrap();
    let back: Vec<Remainder> =
        norito::decode_canonical_with_limits(&wire, norito::canonical_decode_limits(wire.len()))
            .unwrap();
    assert_eq!(back, rows);
}

#[cfg(unix)]
#[test]
fn a_seat_without_the_file_accepts_no_remainder() {
    let (_folder, root) = private_folder();
    let local = || PrivateDirectory::open(&root).unwrap();
    assert!(on_file(&local()).unwrap().rows().is_empty());
    let (world, ..) = open_world();
    assert!(world.check(on_file(&local()).unwrap().rows()).is_err());

    let text = file(&exact());
    crate::migration::publish(&root.join(RECORD), text.as_bytes()).unwrap();
    assert_eq!(on_file(&local()).unwrap().rows(), exact());
    assert!(world.check(on_file(&local()).unwrap().rows()).is_ok());
    std::fs::remove_file(root.join(RECORD)).unwrap();
    crate::migration::publish(&root.join(RECORD), b"everything\n").unwrap();
    assert!(on_file(&local()).is_err());
}

#[test]
fn the_command_reads_one_pinned_snapshot_and_fails_while_money_is_open() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, world: &World| {
        let state = world.snapshot();
        let path = folder.path().join(name);
        std::fs::write(&path, &state).unwrap();
        [path.to_str().unwrap().to_owned(), hex::encode(hash(&state))]
    };
    let open = write("open", &open_world().0);
    let text = run(&open).unwrap_err().to_string();
    assert!(text.starts_with("offline_money_refused=1711"), "{text}");
    assert!(text.contains("open=52.12 "), "{text}");
    let zero = write("zero", &settled_world());
    run(&zero).unwrap();
    // Another pin, and an argument that wants to accept something.
    assert!(run(&[zero[0].clone(), open[1].clone()]).is_err());
    let [snapshot, pin] = open;
    assert!(run(&[snapshot, pin, "accept".to_owned()]).is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}

/// The last programs before the cut hold the complete snapshot and the signed choices. The
/// rows must come from the signatures. A file of the seat cannot stand in for them: the
/// types differ, and `check_signed` reads no folder.
#[test]
fn the_cut_run_takes_the_accepted_amounts_from_the_signatures_alone() {
    let (world, alpha, _) = open_world();
    let snapshot = world.snapshot();
    let money = check_signed(&snapshot, &signed(&snapshot, exact())).unwrap();
    let text = lines(&money).join("\n");
    assert!(text.contains("signed by the four validators"), "{text}");
    assert!(!text.contains("NOT SIGNED"), "{text}");

    // Four valid signatures over an empty list do not make open money disappear.
    let text = check_signed(&snapshot, &signed(&snapshot, Vec::new()))
        .unwrap_err()
        .to_string();
    assert!(text.starts_with("offline_money_refused=1711"), "{text}");
    assert!(text.contains("open_units=5212 accepted_units=0"), "{text}");
    // Nor do they cover one unit less, or one of two schemes.
    let mut less = exact();
    less[0].units -= 1;
    for rows in [less, vec![remainder(alpha, 5_212)]] {
        let refusal = check_signed(&snapshot, &signed(&snapshot, rows)).unwrap_err();
        assert!(refusal.to_string().contains("=1711"), "{refusal}");
    }
    // The choices belong to one source snapshot.
    let settled = settled_world().snapshot();
    assert!(check_signed(&settled, &signed(&settled, Vec::new())).is_ok());
    let refusal = check_signed(&settled, &signed(&snapshot, Vec::new())).unwrap_err();
    assert!(refusal.to_string().contains("another source"), "{refusal}");
}

#[test]
fn an_unsigned_list_is_named_as_such_and_shows_in_the_compared_digest() {
    let snapshot = open_world().0.snapshot();
    let list = unsigned(&exact());
    let file = check_snapshot(&snapshot, Accepted::Unsigned(&list)).unwrap();
    let text = lines(&file).join("\n");
    assert!(text.contains("NOT SIGNED YET"), "{text}");
    assert!(text.contains(RECORD), "{text}");
    assert!(
        text.contains(&hex::encode(file.accepted_sha256())),
        "{text}"
    );
    // The same rows have one digest, signed or not. No list has another one.
    let sealed = check_signed(&snapshot, &signed(&snapshot, exact())).unwrap();
    assert_eq!(sealed.accepted_sha256(), file.accepted_sha256());
    let settled = settled_world().snapshot();
    let none = check_snapshot(&settled, Accepted::Nothing).unwrap();
    assert_ne!(none.accepted_sha256(), file.accepted_sha256());
    let empty = unsigned(&[]);
    let empty = check_snapshot(&settled, Accepted::Unsigned(&empty)).unwrap();
    assert_eq!(none.accepted_sha256(), empty.accepted_sha256());
    // Without a list, and without a World.
    assert!(check_snapshot(&snapshot, Accepted::Nothing).is_err());
    assert!(check_snapshot(b"{}", Accepted::Nothing).is_err());
}

/// `Money` holds what `accepted_digest` gives for the checked rows: from the file, signed, or
/// none. The value is the SHA-256 of their canonical bytes. The same rows in another order have
/// another digest, and the check refuses them. This test sees only this module. It cannot tell
/// whether another file computes the digest by itself.
#[test]
fn money_holds_the_accepted_digest_which_binds_the_order_of_the_rows() {
    let world = open_world().0;
    let snapshot = world.snapshot();
    let rows = exact();
    let digest = accepted_digest(&rows).unwrap();
    let (list, choices) = (unsigned(&rows), signed(&snapshot, rows.clone()));
    for accepted in [Accepted::Unsigned(&list), Accepted::Signed(&choices)] {
        let money = check_snapshot(&snapshot, accepted).unwrap();
        assert_eq!(money.accepted_sha256(), digest);
    }
    // The canonical bytes of the list as the signed choices hold it.
    let held = &choices.choices().accepted_offline_remainders;
    assert_eq!(hash(&norito::encode_canonical(held).unwrap()), digest);
    let none = check_snapshot(&settled_world().snapshot(), Accepted::Nothing).unwrap();
    assert_eq!(none.accepted_sha256(), accepted_digest(&[]).unwrap());

    let turned = [rows[1], rows[0]];
    assert_ne!(accepted_digest(&turned).unwrap(), digest);
    assert_eq!(world.judged(&turned), Err(Refusal::List));
}

/// The captured State at 22,508, against the numbers that `wallet-open.py` found by another
/// way. `TAIRA_REAL_STATE` is the folder with one file for each member of the State.
#[test]
#[ignore = "needs TAIRA_REAL_STATE"]
fn the_captured_state_has_the_exact_open_balance_in_each_scheme() {
    let folder = std::env::var("TAIRA_REAL_STATE").expect("set TAIRA_REAL_STATE");
    let members: BTreeMap<&str, Cow<'_, str>> =
        ["kagemusha_wallet_ledger", "assets", "asset_definitions"]
            .into_iter()
            .map(|name| {
                let path = Path::new(&folder).join(format!("world.{name}.json"));
                (name, Cow::Owned(std::fs::read_to_string(path).unwrap()))
            })
            .collect();
    let tables = Tables::of(&members).unwrap();
    // This also proves that both reserve accounts hold exactly these amounts.
    let schemes = survey(tables).unwrap();
    // Bind each balance to its captured scheme. Asset labels belong to the external State.
    assert_eq!(schemes.len(), 2);
    assert_ne!(schemes[0].name, schemes[1].name);
    let found: BTreeMap<_, _> = schemes
        .iter()
        .map(|row| {
            let counts = (row.loads, row.wallets.len(), row.payouts);
            let amounts = (row.loaded, row.amount(row.open));
            assert!(!row.name.is_empty());
            (hex::encode(&row.scheme[..6]), (counts, amounts))
        })
        .collect();
    assert_eq!(
        found,
        BTreeMap::from([
            (
                "b4c7d928684a".to_owned(),
                ((53, 18, 12), (104_489, "52.12".to_owned()))
            ),
            (
                "684d85907164".to_owned(),
                ((1, 1, 0), (100, "1".to_owned()))
            ),
        ])
    );
    let text = check(tables, Accepted::Nothing).unwrap_err().to_string();
    for part in [
        "scheme=b4c7d928684a",
        "wallets=18 open=52.12 open_units=5212 accepted_units=0",
        "scheme=684d85907164",
        "wallets=1 open=1 open_units=100 accepted_units=0",
    ] {
        assert!(text.contains(part), "{part} is not in {text}");
    }
    let mut exact: Vec<_> = schemes
        .iter()
        .map(|row| remainder((row.scheme, row.asset), row.open))
        .collect();
    let judged = |rows: &[Remainder]| check(tables, Accepted::Unsigned(&unsigned(rows))).is_ok();
    assert!(judged(&exact));
    exact[0].units += 1;
    assert!(!judged(&exact));
}

/// This fails when somebody removes the call from `refuse_cut`. That the importer calls
/// `refuse_cut` before anything else is a test beside `convert`.
#[cfg(unix)]
#[test]
fn refuse_cut_refuses_open_money_unless_its_exact_amount_is_accepted() {
    let (_folder, root) = private_folder();
    let members = open_world().0.members();
    let judged = || {
        let list = on_file(&PrivateDirectory::open(&root).unwrap()).unwrap();
        super::super::refuse_cut(&members, Accepted::Unsigned(&list)).map(|_| ())
    };
    let text = judged().unwrap_err().to_string();
    assert!(text.contains("open_units=5212 accepted_units=0"), "{text}");
    crate::migration::publish(&root.join(RECORD), file(&exact()).as_bytes()).unwrap();
    judged().unwrap();
}
