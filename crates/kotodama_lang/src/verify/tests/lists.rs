//! Bounded lists: mutation through shared handles, snapshots in durable state, and the bounded
//! operations.

use super::{
    ObligationKind, ObligationStatus, describe, fails, not_proved, proved, seiyaku, verify,
};

#[test]
fn a_push_changes_the_length_and_the_last_element() {
    proved(&seiyaku(
        "
    view fn push(int value) authorize(anyone) -> (int, int)
        ensures(result == (1, value))
    {
        var List<int, 4> items = [];
        items.push(value);
        (items.len(), items.get(0).unwrap_or(0))
    }",
    ));
    not_proved(
        "
    view fn push(int value) authorize(anyone) -> int
        ensures(result == 0)
    {
        var List<int, 4> items = [];
        items.push(value);
        items.len()
    }",
    );
}

#[test]
fn copies_of_a_handle_share_one_list() {
    proved(&seiyaku(
        "
    view fn alias() authorize(anyone) -> (int, int)
        ensures(result == (3, 3))
    {
        var List<int, 4> first = [1, 2];
        var second = first;
        second.push(3);
        (first.len(), first.get(2).unwrap_or(0))
    }",
    ));
    // The same program cannot leave the first binding unchanged.
    not_proved(
        "
    view fn alias() authorize(anyone) -> int
        ensures(result == 2)
    {
        var List<int, 4> first = [1, 2];
        var second = first;
        second.push(3);
        first.len()
    }",
    );
}

#[test]
fn a_private_function_changes_the_list_it_receives() {
    // Unfolded: the callee mutates the caller's list through a `var` alias of its parameter.
    proved(&seiyaku(
        "
    fn append(List<int, 4> items) {
        var alias = items;
        alias.push(7);
    }
    view fn caller() authorize(anyone) -> (int, int)
        ensures(result == (2, 7))
    {
        var List<int, 4> items = [1];
        append(items);
        (items.len(), items.get(1).unwrap_or(0))
    }",
    ));
    // Used through its clauses: the caller forgets the list and keeps what `ensures` says.
    proved(&seiyaku(
        "
    fn append(List<int, 4> items)
        requires(items.len() < 4)
        ensures(items.len() == old(items.len()) + 1)
    {
        var alias = items;
        alias.push(7);
    }
    view fn caller() authorize(anyone) -> int
        ensures(result == 2)
    {
        var List<int, 4> items = [1];
        append(items);
        items.len()
    }",
    ));
    not_proved(
        "
    fn append(List<int, 4> items)
        requires(items.len() < 4)
        ensures(items.len() >= 1)
    {
        var alias = items;
        alias.push(7);
    }
    view fn caller() authorize(anyone) -> int
        ensures(result == 1)
    {
        var List<int, 4> items = [1];
        append(items);
        items.get(0).unwrap_or(0)
    }",
    );
}

#[test]
fn durable_state_holds_contents() {
    let source = seiyaku(
        "
    state List<int, 4> saved;
    hajimari() { saved = []; }
    kotoage fn store() authorize(Operator) -> int
        ensures(saved.len() == 1)
        ensures(result == 2)
    {
        var List<int, 4> items = [5];
        saved = items;
        items.push(6);
        let copy = saved;
        var changed = copy;
        changed.push(9);
        items.len()
    }
    kotoage fn read_twice() authorize(Operator) -> int
        ensures(saved == old(saved))
        ensures(result == old(saved.len()))
    {
        var first = saved;
        let second = saved;
        let _ = first.try_push(1);
        second.len()
    }",
    );
    proved(&source);
}

#[test]
fn fallible_operations_report_and_preserve() {
    proved(&seiyaku(
        "
    view fn full() authorize(anyone) -> (bool, int, bool, int)
        ensures(result == (true, 1, true, 5))
    {
        var List<int, 1> items = [5];
        let pushed = items.try_push(6);
        let set = items.try_set(3, 7);
        (pushed.is_err(), items.len(), set.is_err(), items.get(0).unwrap_or(0))
    }
    view fn popped() authorize(anyone) -> (int, int, bool)
        ensures(result == (3, 2, true))
    {
        var List<int, 4> items = [1, 2, 3];
        let last = items.pop();
        var empty = items.take(0);
        let nothing = empty.pop();
        (last.unwrap_or(0), items.len(), nothing.is_none())
    }",
    ));
}

#[test]
fn checked_operations_are_bounds_obligations() {
    fails(
        &seiyaku(
            "
    #[verified]
    view fn put(int index) authorize(anyone) -> int {
        var List<int, 4> items = [1, 2];
        items.set(index, 5);
        items.len()
    }",
        ),
        ObligationStatus::Refuted,
        Some(ObligationKind::Bounds),
        "inside the list",
    );
    proved(&seiyaku(
        "
    #[verified]
    view fn put(int index) authorize(anyone) -> int
        requires(index >= 0 && index < 2, E::Bad)
        ensures(result == 2)
    {
        var List<int, 4> items = [1, 2];
        items.set(index, 5);
        items.len()
    }",
    ));
}

#[test]
fn copies_comprehensions_and_traversals() {
    proved(&seiyaku(
        "
    view fn shapes() authorize(anyone) -> (int, int, int, int, int)
        ensures(result == (2, 4, 6, 2, 3))
    {
        let List<int, 4> numbers = [1, 2, 3];
        let doubled = [number * 2 for number in numbers if number > 1];
        let first = numbers.take(2);
        var indexed = numbers.enumerate();
        let _ = indexed.pop();
        (doubled.len(), doubled.get(0).unwrap_or(0), doubled.get(1).unwrap_or(0), first.len(), numbers.len())
    }
    view fn live() authorize(anyone) -> int
        ensures(result == 13)
    {
        var List<int, 4> numbers = [1, 2, 3];
        var total = 0;
        for number in numbers {
            if total == 0 {
                numbers.set(2, 10);
                numbers.push(100);
            }
            total += number;
        }
        total
    }",
    ));
}

#[test]
fn a_loop_invariant_covers_a_growing_list() {
    proved(&seiyaku(
        "
    view fn fill() authorize(anyone) -> int
        ensures(result == 40)
    {
        var List<int, 40> out = [];
        for i in range(40) invariant(out.len() == i && i <= 40) {
            out.push(i);
        }
        out.len()
    }",
    ));
}

#[test]
fn widening_copies_the_outer_list_and_shares_the_inner_ones() {
    // The same program as the VM regression `boundaries` in `koto_test_driver_tests.rs`.
    let report = verify(&seiyaku(
        "
    state int evaluations;
    hajimari() { evaluations = 0; }
    fn produced() -> List<int, 2> { evaluations += 1; [1] }
    fn append(List<int, 4> input) -> List<int, 4> {
        var output = input;
        output.push(2);
        output
    }
    fn expanded(List<int, 2> input, bool choose) -> List<int, 4> {
        if choose { input } else { [] }
    }
    fn expanded_nested(List<List<int, 2>, 1> input) -> List<List<int, 2>, 2> {
        input
    }
    kotoage fn compute() authorize(anyone) -> (int, int, int, int, int, int)
        ensures(result == (1, 2, 1, 2, 1, 2))
    {
        evaluations = 0;
        let produced_result = append(produced());
        let List<int, 2> original = [1];
        var copied = expanded(original, true);
        copied.push(3);
        let List<List<int, 2>, 1> nested = [[5]];
        var wide_nested = expanded_nested(nested);
        var shared_inner = wide_nested.get(0).expect(E::Bad);
        shared_inner.push(8);
        wide_nested.push([9]);
        (evaluations, produced_result.len(), original.len(), copied.len(), nested.len(), nested.get(0).expect(E::Bad).len())
    }",
    ));
    assert!(report.is_proved(), "{}", describe(&report));
}

#[test]
fn a_callee_that_may_return_its_argument_is_refused() {
    fails(
        &seiyaku(
            "
    fn same(List<int, 4> items) -> List<int, 4>
        ensures(result.len() == items.len())
    {
        items
    }
    view fn caller() authorize(anyone) -> int
        ensures(result == 1)
    {
        let List<int, 4> items = [1];
        var other = same(items);
        other.push(2);
        items.len()
    }",
        ),
        ObligationStatus::Unsupported,
        None,
        "returns a List and receives one",
    );
}

#[test]
fn a_page_holds_distinct_current_entries() {
    proved(&seiyaku(
        "
    state StateMap<AccountId, int> points;
    hajimari() {}
    kotoage fn scan(AccountId owner) authorize(Operator) -> int
        ensures(result <= 4)
    {
        points[owner] = 7;
        let page = points.page(after: Option::none, limit: 4);
        for item in page.items {
            prove(points.contains(item.0));
            prove(points.get(item.0).unwrap_or(0) == item.1);
        }
        if page.items.len() == 2 {
            let first = page.items.get(0).expect(E::Bad);
            let second = page.items.get(1).expect(E::Bad);
            prove(first.0 != second.0);
        }
        let taken = points.take(3);
        taken.len() + 1
    }",
    ));
    // Which entries a page holds is not known: the written entry need not be on it.
    not_proved(
        "
    state StateMap<AccountId, int> points;
    hajimari() {}
    kotoage fn scan(AccountId owner) authorize(Operator) -> bool
        ensures(result)
    {
        points[owner] = 7;
        let items = points.take(4);
        items.len() > 0
    }",
    );
}
