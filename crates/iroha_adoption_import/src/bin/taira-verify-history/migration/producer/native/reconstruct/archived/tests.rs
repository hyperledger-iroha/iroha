use super::*;
use crate::migration::producer::native::inventory::fixture;

const HEIGHT: u64 = 12;

/// Run `read` with the old State of the comparison tests.
fn with_old<T>(source: &str, read: impl FnOnce(&Old<'_>) -> T) -> T {
    let mut state = parts(source).unwrap();
    let text = state.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    let settled = stakes::settle(&mut state, &mut world, HEIGHT).unwrap();
    let addresses = source_accounts(&world).unwrap().addresses;
    read(&Old {
        state: &state,
        world: &world,
        addresses: &addresses,
        height: HEIGHT,
        settled: &settled,
    })
}

fn row(old: &Old<'_>, key: &str) -> Archived {
    Archived {
        table: "triggers",
        key: format!("{key} at {}", old.height),
        owner: "somebody".to_owned(),
        why: "a synthetic reason",
        signed: true,
        undo: false,
        sha256: Archived::digest("{}"),
        kept: false,
        detail: String::new(),
    }
}

/// Every module gives its rows, and one that refuses does not hide the causes of the others.
#[test]
fn the_list_has_the_rows_of_every_module_or_every_cause() {
    let two: Module = |old| Ok(vec![row(old, "one"), row(old, "two")]);
    let none: Module = |_| Ok(Vec::new());
    let last: Module = |old| Ok(vec![row(old, "three")]);
    let bad: Module = |_| Err(vec!["1 in triggers".to_owned(), "2 in triggers".to_owned()]);
    let worse: Module = |old| Err(vec![format!("3 of {}", old.addresses.len().min(1))]);
    with_old(&fixture::pair().source, |old| {
        let keys = |modules: &[Module]| -> Result<Vec<String>, Vec<String>> {
            let rows = joined(old, modules)?;
            Ok(rows.into_iter().map(|row| row.key).collect())
        };
        assert_eq!(
            keys(&[two, none, last]).unwrap(),
            ["one at 12", "two at 12", "three at 12"]
        );
        let causes = keys(&[two, bad, last, worse]).unwrap_err();
        assert_eq!(causes, ["1 in triggers", "2 in triggers", "3 of 1"]);
    });
}

/// A State in which nobody left anything, and one without a table that a module reads.
#[test]
fn a_state_without_such_rows_gives_an_empty_list_and_a_damaged_one_gives_none() {
    let source = fixture::pair().source;
    with_old(&source, |old| assert_eq!(collect(old), Ok(Vec::new())));
    with_old(&source, |old| {
        let mut world = old.world.clone();
        assert!(world.remove("contract_code_uploads").is_some());
        let causes = collect(&Old {
            world: &world,
            ..*old
        });
        assert_eq!(causes, Err(vec!["1770".to_owned()]));
        assert!(world.remove("domains").is_some());
        let causes = collect(&Old {
            world: &world,
            ..*old
        });
        assert_eq!(causes, Err(vec!["47".to_owned()]));
    });
}
