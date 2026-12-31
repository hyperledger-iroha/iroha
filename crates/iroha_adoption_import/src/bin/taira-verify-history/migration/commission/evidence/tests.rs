//! Tests of the evidence file. Every name, count and digest in them is synthetic.
use super::*;
use sha2::{Digest as _, Sha256};
use std::fmt::Write as _;

fn release() -> Vec<u8> {
    release::example(0x1a, 2, 5)
}

/// A file about `release` with a line for every name. One rehearsal did not run, and two tests
/// of one group were ignored.
fn good() -> String {
    let digest = |byte: &str| byte.repeat(32);
    let mut ran = String::new();
    for (kind, name) in NAMES {
        if kind == Kind::Ran && !matches!(name, "chain" | "commission") {
            writeln!(
                ran,
                "ran {name} passed=1 failed=0 ignored=0 log={}",
                digest("b3")
            )
            .unwrap();
        }
    }
    format!(
        "taira-runtime-evidence:v1\n\
         commit {}\n\
         image {}\n\
         record {}\n\
         definitions {}\n\
         rehearsal state-conversion 22508 {} passed log={}\n\
         ran chain passed=71 failed=0 ignored=2 log={}\n\
         ran commission passed=9 failed=0 ignored=0 log={}\n\
         {ran}\
         not-run chain:ignored the captured files are not on this machine\n\
         not-run four-seat-votes needs a decision about test keys\n\
         reviewed-by consensus {}\n\
         reviewed-by signing {}\n\
         reviewed-by state {}\n",
        "1".repeat(40),
        digest("1a"),
        digest("0a"),
        digest("06"),
        digest("a1"),
        digest("a2"),
        digest("b1"),
        digest("b2"),
        digest("c1"),
        digest("c2"),
        digest("c3"),
    )
}

fn check(text: &str) -> Result<Evidence> {
    Evidence::check(text.as_bytes(), &release::decode(&release())?)
}

fn refusal(text: &str) -> String {
    check(text).unwrap_err().to_string()
}

#[test]
fn the_page_shows_every_line_and_claims_no_check_of_them() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join(FILE), good()).unwrap();
    let file = Evidence::file(folder.path()).unwrap();
    let evidence = Evidence::open(&file, &release()).unwrap();
    assert_eq!(evidence.sha256(), <[u8; 32]>::from(Sha256::digest(good())));

    let page = evidence.lines();
    assert_eq!(
        page[0],
        "Stated by the people who tested this release, not checked by this program"
    );
    // What was not run is the first thing that a reader sees. Operation 2 shows the same lines.
    let not_run = [
        "  not-run chain:ignored the captured files are not on this machine",
        "  not-run four-seat-votes needs a decision about test keys",
    ];
    assert_eq!(page[1..3], not_run);
    assert_eq!(evidence.not_run(), not_run);
    let compared = page
        .iter()
        .position(|line| line == "Compared with the release by this program")
        .unwrap();
    for (number, line) in good().lines().enumerate().skip(1) {
        let place = page.iter().position(|shown| *shown == format!("  {line}"));
        let place = place.unwrap_or_else(|| panic!("missing: {line}"));
        // Only the first four stand under the title that claims a comparison.
        assert_eq!(place > compared, number < 5, "{line}");
    }
    assert_eq!(page.len(), good().lines().count() + 1);

    let digest = "a1".repeat(32);
    let all_run = good()
        .replace(
            "not-run chain:ignored the captured files are not on this machine\n\
             not-run four-seat-votes needs a decision about test keys\n",
            "",
        )
        .replace("ignored=2", "ignored=0")
        .replace(
            "rehearsal state",
            &format!("rehearsal four-seat-votes 9 {digest} passed log={digest}\nrehearsal state"),
        );
    let page = check(&all_run).unwrap().lines();
    assert_eq!(page[1], "  They name no test that was not run.");
    assert_eq!(page.len(), all_run.lines().count() + 2);
}

/// The list is the one of the test runs. A file cannot forget one of them, and it cannot hide a
/// strange name among them.
#[test]
fn every_name_of_the_fixed_list_stands_in_the_file_once() {
    let good = good();
    let own = |name: &str| {
        good.split_inclusive('\n')
            .find(|line| line.split(' ').nth(1).map(str::trim_end) == Some(name))
            .unwrap_or_else(|| panic!("no line for {name}"))
    };
    for (kind, name) in NAMES {
        let line = own(name);
        let said = refusal(&good.replacen(line, "", 1));
        let reason = if name == "state-conversion" {
            // It is the only rehearsal that ran.
            "has no line `rehearsal`".to_owned()
        } else {
            format!("says nothing about: {name}.")
        };
        assert!(said.contains(&reason), "{said}");
        // The same name twice, in the right place of the order.
        let said = refusal(&good.replacen(line, &line.repeat(2), 1));
        assert!(said.contains("repeats a name"), "{name}: {said}");
        // Another name in this line, then this name in a line of another kind.
        let said = refusal(&good.replacen(&format!(" {name}"), &format!(" {name}x"), 1));
        assert!(said.contains("not in the fixed list"), "{name}: {said}");
        let digest = "a1".repeat(32);
        let foreign = if kind == Kind::Reviewed {
            format!("ran {name} passed=1 failed=0 ignored=0 log={digest}\n")
        } else {
            format!("reviewed-by {name} {digest}\n")
        };
        let said = refusal(&good.replacen(line, &foreign, 1));
        assert!(said.contains("not in the fixed list"), "{name}: {said}");
    }
    // All missing names are told at once.
    let short = good
        .replacen(own("race"), "", 1)
        .replacen(own("s2-status"), "", 1);
    assert!(refusal(&short).contains("says nothing about: race, s2-status."));
    // The file for the tests of the pages keeps the same rules.
    let example = example(&release());
    Evidence::open(&example, &release()).unwrap();
}

#[test]
fn ignored_tests_need_a_reason() {
    let good = good();
    let reason = "not-run chain:ignored the captured files are not on this machine\n";
    let said = refusal(&good.replacen(reason, "", 1));
    assert!(
        said.contains("chain has 2 ignored tests") && said.contains("not-run chain:ignored REASON"),
        "{said}"
    );
    // A reason for nothing, for a group that did not run, and for something without tests.
    let said = refusal(&good.replacen("ignored=2", "ignored=0", 1));
    assert!(said.contains("explains no ignored test"), "{said}");
    for (from, to) in [
        ("not-run chain:ignored", "not-run commission:ignored"),
        ("not-run chain:ignored", "not-run state:ignored"),
        ("not-run chain:ignored", "not-run chain:other"),
    ] {
        assert!(check(&good.replacen(from, to, 1)).is_err(), "{to}");
    }
}

#[test]
fn a_file_of_another_release_is_refused() {
    let good = good();
    for (from, to) in [
        ("evidence:v1", "evidence:v2"),
        ("commit 1", "commit 2"),
        ("image 1a", "image 1b"),
        ("record 0a", "record 0b"),
        ("definitions 06", "definitions 07"),
        ("image 1a1a", "image 1A1a"),
    ] {
        let changed = good.replacen(from, to, 1);
        assert_ne!(changed, good, "{from}");
        let said = refusal(&changed);
        assert!(said.contains("describes another release"), "{from}: {said}");
    }
    // The file of this release does not fit a release with another image.
    let other = release::example(0x1b, 2, 5);
    assert!(Evidence::open(good.as_bytes(), &other).is_err());
    // The selection contains the height A+1, so another A does not need another file.
    Evidence::open(good.as_bytes(), &release::example(0x1a, 2, 9)).unwrap();
}

#[test]
fn a_statement_that_hides_something_is_refused() {
    let good = good();
    check(&good).unwrap();
    let digest = "a1".repeat(32);
    for (from, to, reason) in [
        ("failed=0", "failed=1", "has a failed test"),
        ("passed=71", "passed=0", "ran no test"),
        ("22508 a1", "22508 A1", "not one of the known"),
        (" passed log=a2", " failed log=a2", "is a failed rehearsal"),
        (" passed log=a2", " ended log=a2", "not one of the known"),
        (" passed log=a2", " log=a2", "not one of the known"),
        ("22508", "022508", "not one of the known"),
        // One group cannot be in both lists.
        ("not-run four-seat-votes", "not-run race", "repeats a name"),
        ("ran commission", "ran chain", "repeats a name"),
        ("ran chain", "ran zchain", "not in the fixed list"),
        ("reviewed-by signing", "reviewed-by state", "repeats a name"),
        // Another form of the same statement.
        ("passed=71", "passed=071", "not one of the known"),
        ("passed=71", "passed=+71", "not one of the known"),
        ("ignored=2", "ignored=some", "not one of the known"),
        (" ignored=2", "", "not one of the known"),
        ("log=b1", "log=B1", "not one of the known"),
        ("ran chain", "ran  chain", "not one of the known"),
        (
            " needs a decision about test keys",
            "",
            "not one of the known",
        ),
        (
            "reviewed-by signing",
            "approved-by signing",
            "not one of the known",
        ),
        (digest.as_str(), &digest[..62], "not one of the known"),
        ("not-run", "\nnot-run", "not one of the known"),
        ("not-run four", "not-run \u{e9}", "printable"),
        ("not-run four", "not-run\tfour", "printable"),
    ] {
        let changed = good.replacen(from, to, 1);
        assert_ne!(changed, good, "{from}");
        let said = refusal(&changed);
        assert!(said.contains(reason), "{from} -> {to}: {said}");
    }
    // Moved lines: the kinds stand in one order, and the names of a kind too.
    let (head, last) = good.split_once("reviewed-by consensus").unwrap();
    let (start, middle) = head.split_once("rehearsal state").unwrap();
    let moved = format!("{start}reviewed-by consensus{last}rehearsal state{middle}");
    assert!(refusal(&moved).contains("fixed order"));
    for [first, second] in [
        ["ran chain", "ran commission"],
        ["not-run chain", "not-run four"],
    ] {
        let line = |word: &str| {
            good.split_inclusive('\n')
                .find(|line| line.starts_with(word))
                .unwrap()
        };
        let (first, second) = (line(first), line(second));
        let turned = good.replacen(&format!("{first}{second}"), &format!("{second}{first}"), 1);
        assert_ne!(turned, good);
        assert!(refusal(&turned).contains("fixed order"));
    }
}

#[test]
fn an_incomplete_or_long_file_is_refused() {
    let good = good();
    let without = |word: &str| {
        good.split_inclusive('\n')
            .filter(|line| !line.starts_with(word))
            .collect::<String>()
    };
    for word in ["rehearsal", "ran", "reviewed-by"] {
        assert!(refusal(&without(word)).contains(&format!("no line `{word}`")));
    }
    assert!(refusal(good.trim_end()).contains("line break"));
    assert!(refusal("taira-runtime-evidence:v1\n").contains("incomplete"));

    let long = "x".repeat(200);
    let wide = good.replacen("four-seat-votes", &long, 1);
    assert!(refusal(&wide).contains("short text"));
    let mut many = String::new();
    for n in 0..200 {
        writeln!(many, "not-run test-{n:03} no time").unwrap();
    }
    let many = good.replacen("reviewed-by signing", &(many + "reviewed-by signing"), 1);
    assert!(refusal(&many).contains("short text"));

    let folder = tempfile::tempdir().unwrap();
    let read = || Evidence::file(folder.path());
    // The missing file is named.
    assert!(read().unwrap_err().to_string().contains(FILE));
    std::fs::write(folder.path().join(FILE), vec![b'a'; LIMIT + 1]).unwrap();
    assert!(read().is_err());
}
