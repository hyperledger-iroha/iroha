//! Every fact kind over small and random call graphs, in every declaration order that matters.

use super::*;
use crate::ast::SourceLocation;

/// A call argument, described by what the call site proves about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Arg {
    /// A constant that has every kind of fact.
    Fact(u32),
    /// A value known only at run time.
    Dynamic,
    /// The caller's own parameter.
    Forward,
}

/// Name, calls in program order, and whether something outside the program can start it.
type Declaration<'a> = (&'a str, Vec<(&'a str, Arg)>, bool);

const PARAMETER: ir::Temp = ir::Temp(0);

/// Fact maps owned by a test.
#[derive(Default)]
struct Owned {
    literals: HashMap<Key, String>,
    literal_kinds: HashMap<Key, ir::DataRefKind>,
    string_literals: HashSet<Key>,
    state_paths: HashMap<Key, StatePathHint>,
    instruction_access: HashMap<Key, AccessSets>,
    authority: HashSet<Key>,
}

/// The facts of one parameter, in a form that a test can compare.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    literal: Option<u32>,
    state_path: Option<u32>,
    instruction_access: Option<BTreeSet<u32>>,
    authority: bool,
}

fn access(id: u32) -> AccessSets {
    let mut set = AccessSets::default();
    set.writes.insert(id.to_string());
    set
}

/// Build one-parameter functions in the given order, propagate, and read each parameter.
///
/// `Fact(0)` is the only constant that also is the transaction authority.
fn run(declarations: &[Declaration<'_>], redefined: &[&str]) -> HashMap<String, Found> {
    let mut facts = Owned::default();
    let mut functions = Vec::new();
    let mut parameters = HashMap::new();
    for (index, (name, calls, _)) in declarations.iter().enumerate() {
        parameters.insert((index, 0), PARAMETER);
        let mut instrs = vec![ir::Instr::LoadVar {
            dest: PARAMETER,
            name: "x".to_owned(),
        }];
        for (position, (callee, argument)) in calls.iter().enumerate() {
            let temporary = match argument {
                Arg::Forward => PARAMETER,
                Arg::Fact(_) | Arg::Dynamic => ir::Temp(position + 1),
            };
            if let Arg::Fact(id) = argument {
                let key = (index, temporary);
                facts.literals.insert(key, id.to_string());
                facts.literal_kinds.insert(key, ir::DataRefKind::Quantity);
                facts
                    .state_paths
                    .insert(key, StatePathHint::NameBase(id.to_string()));
                facts.instruction_access.insert(key, access(*id));
                if *id == 0 {
                    facts.authority.insert(key);
                }
            }
            instrs.push(if position % 2 == 0 {
                ir::Instr::Call {
                    callee: (*callee).to_owned(),
                    args: vec![temporary],
                    dest: None,
                }
            } else {
                ir::Instr::CallMulti {
                    callee: (*callee).to_owned(),
                    args: vec![temporary],
                    dests: vec![ir::Temp(calls.len() + 1), ir::Temp(calls.len() + 2)],
                }
            });
        }
        functions.push(ir::Function {
            name: (*name).to_owned(),
            params: vec!["x".to_owned()],
            blocks: vec![ir::BasicBlock {
                label: ir::Label(0),
                instrs,
                terminator: ir::Terminator::Return(None),
            }],
            entry: ir::Label(0),
            location: SourceLocation { line: 1, column: 1 },
        });
    }
    let external = declarations
        .iter()
        .filter(|(_, _, external)| *external)
        .map(|(name, _, _)| (*name).to_owned())
        .collect();
    let redefined = declarations
        .iter()
        .enumerate()
        .filter(|(_, (name, _, _))| redefined.contains(name))
        .map(|(index, _)| (index, PARAMETER))
        .collect();
    propagate(
        &ir::Program { functions },
        &parameters,
        &external,
        &redefined,
        &mut Facts {
            literals: &mut facts.literals,
            literal_kinds: &mut facts.literal_kinds,
            string_literals: &mut facts.string_literals,
            state_paths: &mut facts.state_paths,
            instruction_access: &mut facts.instruction_access,
            authority: &mut facts.authority,
        },
    );
    let parse = |raw: &String| raw.parse::<u32>().expect("test constants are numbers");
    declarations
        .iter()
        .enumerate()
        .map(|(index, (name, _, _))| {
            let key = (index, PARAMETER);
            assert_eq!(
                facts.literals.contains_key(&key),
                facts.literal_kinds.contains_key(&key),
                "a literal and its kind are one fact"
            );
            let found = Found {
                literal: facts.literals.get(&key).map(parse),
                state_path: facts
                    .state_paths
                    .get(&key)
                    .and_then(StatePathHint::name_base)
                    .map(|raw| parse(&raw.to_owned())),
                instruction_access: facts
                    .instruction_access
                    .get(&key)
                    .map(|set| set.writes.iter().map(parse).collect()),
                authority: facts.authority.contains(&key),
            };
            ((*name).to_owned(), found)
        })
        .collect()
}

/// What a parameter must have when `values` are all constants that can reach it, or when a
/// run-time value can reach it too.
fn expected(values: &BTreeSet<Arg>) -> Found {
    let constants: Option<BTreeSet<u32>> = values
        .iter()
        .map(|value| match value {
            Arg::Fact(id) => Some(*id),
            Arg::Dynamic | Arg::Forward => None,
        })
        .collect();
    let Some(constants) = constants.filter(|constants| !constants.is_empty()) else {
        return Found::default();
    };
    let only = (constants.len() == 1).then(|| *constants.first().expect("one constant"));
    Found {
        literal: only,
        state_path: only,
        authority: only == Some(0),
        instruction_access: Some(constants),
    }
}

/// Every order of a short list.
fn orders<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.is_empty() {
        return vec![Vec::new()];
    }
    (0..items.len())
        .flat_map(|first| {
            let mut rest = items.to_vec();
            let head = rest.remove(first);
            orders(&rest).into_iter().map(move |mut order| {
                order.insert(0, head.clone());
                order
            })
        })
        .collect()
}

/// Check one shape in every declaration order.
fn check(declarations: &[Declaration<'_>], reaching: &[(&str, &[Arg])]) {
    for order in orders(declarations) {
        let found = run(&order, &[]);
        for (name, values) in reaching {
            let names: Vec<_> = order.iter().map(|(name, _, _)| *name).collect();
            assert_eq!(
                found[*name],
                expected(&values.iter().copied().collect()),
                "{name} in {names:?}"
            );
        }
    }
}

#[test]
fn a_fact_that_a_later_caller_refutes_leaves_nothing_behind() {
    // The authority (0) and a plain constant (7) both reach a chain that a run-time value and
    // another constant also reach.
    for constant in [Arg::Fact(0), Arg::Fact(7)] {
        for other in [Arg::Dynamic, Arg::Fact(3)] {
            let reaching: &[Arg] = &[constant, other];
            // The reported shape, and the same chain one function longer.
            check(
                &[
                    ("literal", vec![("outer", constant)], true),
                    ("outer", vec![("inner", Arg::Forward); 2], false),
                    ("inner", vec![], false),
                    ("other", vec![("outer", other)], true),
                ],
                &[("outer", reaching), ("inner", reaching)],
            );
            check(
                &[
                    ("literal", vec![("a", constant)], true),
                    ("a", vec![("b", Arg::Forward)], false),
                    ("b", vec![("c", Arg::Forward)], false),
                    ("c", vec![], false),
                    ("other", vec![("a", other)], true),
                ],
                &[("a", reaching), ("b", reaching), ("c", reaching)],
            );
            // A diamond whose two sides see different callers.
            check(
                &[
                    (
                        "literal",
                        vec![("left", constant), ("right", constant)],
                        true,
                    ),
                    ("left", vec![("bottom", Arg::Forward)], false),
                    ("right", vec![("bottom", Arg::Forward)], false),
                    ("bottom", vec![], false),
                    ("other", vec![("right", other)], true),
                ],
                &[
                    ("left", &[constant]),
                    ("right", reaching),
                    ("bottom", reaching),
                ],
            );
            // One function reached directly and through another.
            check(
                &[
                    (
                        "literal",
                        vec![("inner", constant), ("outer", constant)],
                        true,
                    ),
                    ("outer", vec![("inner", Arg::Forward)], false),
                    ("inner", vec![], false),
                    ("other", vec![("outer", other)], true),
                ],
                &[("outer", reaching), ("inner", reaching)],
            );
        }
    }
}

#[test]
fn facts_that_every_caller_shares_reach_the_end_of_a_chain() {
    check(
        &[
            ("first", vec![("outer", Arg::Fact(0))], true),
            ("second", vec![("outer", Arg::Fact(0))], true),
            ("outer", vec![("inner", Arg::Forward)], false),
            ("inner", vec![], false),
        ],
        &[("outer", &[Arg::Fact(0)]), ("inner", &[Arg::Fact(0)])],
    );
}

#[test]
fn outside_callers_cycles_and_redefinitions_get_no_facts() {
    let none = Found::default();
    // Something outside the program may start `entry` with another argument.
    let found = run(
        &[
            ("caller", vec![("entry", Arg::Fact(7))], true),
            ("entry", vec![("inner", Arg::Forward)], true),
            ("inner", vec![], false),
        ],
        &[],
    );
    assert_eq!((&found["entry"], &found["inner"]), (&none, &none));
    // The compiler refuses recursion earlier; the pass must stay sound without that.
    let found = run(
        &[
            ("caller", vec![("even", Arg::Fact(7))], true),
            ("even", vec![("odd", Arg::Forward)], false),
            (
                "odd",
                vec![("even", Arg::Forward), ("leaf", Arg::Forward)],
                false,
            ),
            ("leaf", vec![], false),
        ],
        &[],
    );
    assert_eq!(
        [&found["even"], &found["odd"], &found["leaf"]],
        [&none, &none, &none]
    );
    let chain = [
        ("caller", vec![("outer", Arg::Fact(7))], true),
        ("outer", vec![("inner", Arg::Forward)], false),
        ("inner", vec![], false),
    ];
    let found = run(&chain, &["outer"]);
    assert_eq!((&found["outer"], &found["inner"]), (&none, &none));
    // A function that nothing calls has no proof of anything.
    assert_eq!(run(&chain[1..], &[])["outer"], none);
}

#[test]
fn a_call_that_omits_an_argument_proves_nothing_about_it() {
    assert_eq!(agreed([Some(1), Some(1)].into_iter()), Some(1));
    assert_eq!(agreed([Some(1), Some(2)].into_iter()), None);
    assert_eq!(agreed([Some(1), None].into_iter()), None);
    assert_eq!(agreed([None, Some(1)].into_iter()), None);
    assert_eq!(agreed(std::iter::empty::<Option<u32>>()), None);

    let mut owned = Owned::default();
    let mut facts = Facts {
        literals: &mut owned.literals,
        literal_kinds: &mut owned.literal_kinds,
        string_literals: &mut owned.string_literals,
        state_paths: &mut owned.state_paths,
        instruction_access: &mut owned.instruction_access,
        authority: &mut owned.authority,
    };
    let first = ir::Temp(1);
    let second = ir::Temp(2);
    facts.authority.extend([(0, first), (0, second)]);
    facts.instruction_access.insert((0, first), access(1));
    facts.instruction_access.insert((0, second), access(2));
    let sites: &[Site<'_>] = &[(0, &[first, second]), (0, &[first])];
    facts.decide((1, first), 0, sites);
    facts.decide((1, second), 1, sites);
    assert!(facts.authority.contains(&(1, first)));
    assert!(!facts.authority.contains(&(1, second)));
    assert!(facts.instruction_access.get(&(1, first)) == Some(&access(1)));
    assert!(!facts.instruction_access.contains_key(&(1, second)));
}

#[test]
fn random_call_graphs_match_the_values_that_can_reach_each_parameter() {
    const NAMES: [&str; 8] = ["f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7"];
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).expect("31 bits fit usize") % bound
    };
    let mut forwarded_facts = 0;
    for _ in 0..4_000 {
        let count = 2 + random(NAMES.len() - 1);
        // `NAMES[i]` calls only later names, so the graph has no cycle. The first two are entries.
        let mut declarations: Vec<Declaration<'_>> = (0..count)
            .map(|caller| {
                let calls = (0..random(4))
                    .filter(|_| caller + 1 < count)
                    .map(|_| {
                        let callee = caller + 1 + random(count - caller - 1);
                        let argument = match random(8) {
                            0 => Arg::Dynamic,
                            1 => Arg::Fact(1),
                            2 | 3 => Arg::Fact(0),
                            _ => Arg::Forward,
                        };
                        (NAMES[callee], argument)
                    })
                    .collect();
                (NAMES[caller], calls, caller < 2)
            })
            .collect();
        // Collect every value that can arrive, caller first. Entry arguments are run-time values.
        let mut arriving: HashMap<&str, BTreeSet<Arg>> = HashMap::new();
        for (name, calls, external) in &declarations {
            let own = if *external {
                BTreeSet::from([Arg::Dynamic])
            } else {
                // A function that nothing calls never runs; the pass still must claim nothing.
                arriving
                    .get(*name)
                    .cloned()
                    .unwrap_or_else(|| BTreeSet::from([Arg::Dynamic]))
            };
            arriving.insert(*name, own.clone());
            for (callee, argument) in calls {
                let values = arriving.entry(*callee).or_default();
                match argument {
                    Arg::Forward => values.extend(&own),
                    Arg::Fact(_) | Arg::Dynamic => {
                        values.insert(*argument);
                    }
                }
            }
        }
        for index in (1..count).rev() {
            declarations.swap(index, random(index + 1));
        }
        let found = run(&declarations, &[]);
        for (name, calls, _) in &declarations {
            assert_eq!(
                found[*name],
                expected(&arriving[*name]),
                "{name} in {declarations:?}"
            );
            if found[*name].literal.is_some() {
                forwarded_facts += calls
                    .iter()
                    .filter(|(_, argument)| *argument == Arg::Forward)
                    .count();
            }
        }
    }
    assert!(
        forwarded_facts > 100,
        "the sample must exercise forwarded facts, not only refused ones"
    );
}
