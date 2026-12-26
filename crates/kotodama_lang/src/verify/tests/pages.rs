//! `StateMap` pages: what a page without a continuation says about the whole map.

use super::{not_proved, proved, seiyaku};

const POINTS: &str = "
    state StateMap<AccountId, int> points;
    hajimari() {}";

#[test]
fn a_whole_page_covers_every_entry() {
    proved(&seiyaku(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let page = points.page(after: Option::none, limit: 4);
        if page.next.is_some() {{
            return false;
        }}
        prove(page.items.len() < 4);
        for item in page.items {{
            if item.1 < 0 {{
                return false;
            }}
        }}
        prove(forall(AccountId owner: points.get(owner).unwrap_or(0) >= 0));
        true
    }}"
    )));
}

#[test]
fn a_page_with_a_continuation_or_a_cursor_is_not_the_whole_map() {
    // A continuation means positions may remain.
    not_proved(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let page = points.page(after: Option::none, limit: 4);
        for item in page.items {{
            if item.1 < 0 {{
                return false;
            }}
        }}
        prove(forall(AccountId owner: points.get(owner).unwrap_or(0) >= 0));
        true
    }}"
    ));
    // A last page that started at a cursor holds only the keys after it.
    not_proved(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let first = points.page(after: Option::none, limit: 2);
        let page = points.page(after: first.next, limit: 2);
        if page.next.is_some() {{
            return false;
        }}
        for item in page.items {{
            if item.1 < 0 {{
                return false;
            }}
        }}
        prove(forall(AccountId owner: points.get(owner).unwrap_or(0) >= 0));
        true
    }}"
    ));
}

/// A page from a cursor continues in key order where the previous page stopped: two pages, the
/// second without a continuation, hold every present key between them, and they share none.
#[test]
fn pages_from_a_cursor_continue_in_key_order() {
    proved(&seiyaku(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let first = points.page(after: Option::none, limit: 2);
        let rest = points.page(after: first.next, limit: 2);
        if rest.next.is_some() {{
            return false;
        }}
        for item in first.items {{
            if item.1 < 0 {{
                return false;
            }}
        }}
        for item in rest.items {{
            if item.1 < 0 {{
                return false;
            }}
        }}
        prove(forall(AccountId owner: points.get(owner).unwrap_or(0) >= 0));
        true
    }}"
    )));
    proved(&seiyaku(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let first = points.page(after: Option::none, limit: 2);
        if first.next.is_none() {{
            return false;
        }}
        let rest = points.page(after: first.next, limit: 2);
        for a in first.items {{
            for b in rest.items {{
                prove(a.0 != b.0);
            }}
        }}
        true
    }}"
    )));
}

/// Starting again from the first key reads the same keys again.
#[test]
fn a_page_from_the_first_key_again_repeats_keys() {
    not_proved(&format!(
        "{POINTS}
    view fn audit() authorize(anyone) -> bool {{
        let first = points.page(after: Option::none, limit: 2);
        if first.next.is_none() {{
            return false;
        }}
        let rest = points.page(after: Option::none, limit: 2);
        for a in first.items {{
            for b in rest.items {{
                prove(a.0 != b.0);
            }}
        }}
        true
    }}"
    ));
}
