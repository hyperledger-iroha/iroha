//! Regression tests for source, proof, publication and VM behavior in the Kotodama review.

use norito::json::{self, Value};
use std::{fs, path::PathBuf, process::Command};

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let root = super::out_dir().join(format!("review-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for entry in fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/review")).unwrap() {
            let source = entry.unwrap().path();
            if source.extension().is_some_and(|ext| ext == "ko") {
                fs::copy(&source, root.join(source.file_name().unwrap())).unwrap();
            }
        }
        Self(root)
    }

    fn run(&self, args: &[&str], succeeds: bool, expected: &str) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_koto"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let text = format!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.status.success(), succeeds, "{args:?}\n{text}");
        assert!(
            text.contains(expected),
            "{args:?} missing {expected:?}\n{text}"
        );
        stdout
    }

    fn report(&self, flags: &[&str], succeeds: bool) -> Value {
        let mut args = vec!["verify", "--format", "json"];
        args.extend_from_slice(flags);
        let text = self.run(&args, succeeds, "iroha.proof_report.v1");
        json::from_str(&text).expect("machine-readable verification report")
    }

    fn edit(&self, path: &str, before: &str, after: &str) {
        let path = self.0.join(path);
        let original = fs::read_to_string(&path).unwrap();
        assert!(original.contains(before));
        fs::write(path, original.replace(before, after)).unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn numeric_witness_literal_and_vm_agree_on_mantissa_overflow() {
    let p = Project::new("numbers");
    for source in ["decimal_witness.ko", "quantity_witness.ko"] {
        let report = p.report(&["--bytecode", "--include-artifacts", source], false);
        assert_eq!(report["proved"], Value::Bool(false));
        assert!(report["subject"].get("artifact_hex").is_none());
        assert_eq!(
            report["checkers"][1]["status"],
            Value::String("checked".into())
        );
    }
    p.run(&["check", "exact_literal_ok.ko"], true, "");
    p.run(
        &["check", "exact_literal.ko"],
        false,
        "E_DECIMAL_MANTISSA_OVERFLOW",
    );
    p.run(&["test", "step.test.ko"], false, "MantissaOverflow");
}

#[test]
fn lean_replays_both_sides_of_the_decimal_boundary() {
    let lean = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../formal/lean");
    if !lean.is_dir()
        || Command::new("lake")
            .arg("--version")
            .current_dir(&lean)
            .output()
            .is_err()
    {
        eprintln!("Lean project or toolchain unavailable for independent certificate replay");
        return;
    }
    let p = Project::new("lean-boundary");
    let mut source = String::from("seiyaku Boundary {\n");
    for ty in ["decimal", "quantity"] {
        source.push_str(&format!(
            r"
            view fn outside_{ty}() authorize(anyone) -> {ty}
                ensures(forall({ty} price: price != result + 0.1))
            {{ 1e153 }}
            view fn inside_{ty}(bool increment) authorize(anyone) -> {ty}
                ensures(exists({ty} price: price == (increment ? result + 0.1 : result)))
            {{ 1e152 }}
        "
        ));
    }
    source.push_str("}\n");
    fs::write(p.0.join("boundary.ko"), source).unwrap();
    let report = p.report(&["--lean", lean.to_str().unwrap(), "boundary.ko"], true);
    assert_eq!(report["totals"]["proved"].as_u64(), Some(4));
    assert!(
        report["checkers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|checker| checker["name"].as_str() == Some("lean")
                && checker["status"].as_str() == Some("checked"))
    );
}

#[test]
fn counted_indices_and_entry_checks_have_the_same_rules_in_tests() {
    let p = Project::new("effects");
    for (source, code) in [
        ("visits", "E_IMMUTABLE_ASSIGNMENT"),
        ("guard", "E_SPEC_IMPURE"),
    ] {
        p.run(
            &["verify", "--bytecode", &format!("{source}.ko")],
            false,
            code,
        );
        p.run(&["test", &format!("{source}.test.ko")], false, code);
    }
    p.run(&["verify", "minter.ko"], false, "E_SPEC_IMPURE");
    p.edit("visits.ko", "i = 0;", "");
    p.edit("visits.test.ko", "expected: 4", "expected: 3");
    p.run(&["test", "visits.test.ko"], true, "1 passed");
    p.edit(
        "guard.ko",
        "requires(true, prepare_error())",
        "requires(true, Reason::Denied)",
    );
    p.edit("guard.test.ko", "expected: 1", "expected: 0");
    p.run(&["test", "guard.test.ko"], true, "1 passed");
}

#[test]
fn source_claims_are_distinct_from_translation_and_vacuous_proofs() {
    let p = Project::new("coverage");
    for flags in [&["coffee.ko"][..], &["--bytecode", "coffee.ko"]] {
        let report = p.report(flags, false);
        assert_eq!(report["specified"], Value::Bool(false));
        assert_eq!(
            report["checkers"][0]["status"],
            Value::String("not_run".into())
        );
        assert_eq!(
            report["entries"][0]["success"],
            Value::String("not_checked".into())
        );
    }
    p.run(&["build", "coffee.ko"], true, "");
    p.run(
        &["build", "--require-coverage", "coffee.ko"],
        false,
        "full coverage",
    );
    let report = p.report(&["--bytecode", "contradictory.ko"], false);
    assert_eq!(
        report["entries"][0]["success"],
        Value::String("unreachable".into())
    );
    p.run(&["build", "contradictory.ko"], false, "vacuous");
    p.edit("contradictory.ko", "years < 0", "years < 10");
    p.edit("contradictory.ko", "years + 1", "years");
    p.run(
        &["build", "--require-coverage", "contradictory.ko"],
        true,
        "",
    );
    let report = p.report(&["--require-coverage", "contradictory.ko"], true);
    assert_eq!(
        report["entries"][0]["success"],
        Value::String("model".into())
    );
    p.run(&["verify", "proof_statement.ko"], false, "refuted prove");
    p.run(
        &["verify", "proof_helper.ko"],
        false,
        "E_RESERVED_DECLARATION",
    );
}

#[test]
fn savings_rejects_deleted_updates_only_when_their_effect_is_specified() {
    let p = Project::new("savings");
    let frame = include_str!("../../../mochi/fixtures/proofs/savings.ko");
    let remove = |source: &str, start: &str, end: &str| {
        let mut text = source.to_owned();
        let offset = text.find(start).unwrap();
        let stop = offset + text[offset..].find(end).unwrap();
        text.replace_range(offset..stop, "");
        text
    };
    // Drop the whole clause, regardless of the formatter's line wrapping.
    let drop_clauses_from = |source: &str, expression: &str| {
        let at = source.find(expression).unwrap();
        let start = source[..at].rfind("        ensures(").unwrap();
        let body = at + source[at..].find("    {").unwrap();
        format!("{}{}", &source[..start], &source[body..])
    };
    let deltas = drop_clauses_from(frame, "forall(AccountId other:");
    let weak = drop_clauses_from(&deltas, "source != destination");
    let noop = |source: &str| remove(source, "        balances[source] =", "    }");
    for (name, source, ok) in [
        ("savings", weak.clone(), true),
        ("savings_noop", noop(&weak), true),
        ("savings_deltas", deltas.clone(), true),
        ("savings_deltas_noop", noop(&deltas), false),
        ("savings_frame", frame.to_owned(), true),
        ("savings_frame_noop", noop(frame), false),
    ] {
        let path = format!("{name}.ko");
        fs::write(p.0.join(&path), source).unwrap();
        p.run(
            &["verify", "--bytecode", &path],
            ok,
            if ok { "proved" } else { "refuted ensures" },
        );
    }
    p.run(
        &["build", "--out", "noop.to", "savings_deltas_noop.ko"],
        false,
        "E_VERIFY_REFUTED",
    );
    assert!(!p.0.join("noop.to").exists());
}

#[test]
fn conditional_ledger_properties_do_not_establish_scope_availability() {
    let p = Project::new("ledger");
    p.run(&["verify", "payer.ko"], true, "proved");
    p.run(&["verify", "verified_payer.ko"], false, "scope");
}

#[test]
fn verified_dependencies_follow_the_exact_publication() {
    let p = Project::new("callee");
    p.run(&["build", "--out", "pool.to", "pool.ko"], true, "");
    p.run(
        &["verify", "--callee", "pool.ko", "quad_caller.ko"],
        true,
        "proved",
    );
    let report = p.report(
        &["--bytecode", "--callee", "pool.ko", "quad_caller.ko"],
        true,
    );
    let build = [
        "build",
        "--bytecode",
        "--callee",
        "pool.ko",
        "--out",
        "app.to",
        "quad_caller.ko",
    ];
    p.run(&build, true, "");
    let actual = fs::read(p.0.join("app.to")).unwrap();
    assert_eq!(
        report["subject"]["image_hash"],
        Value::String(iroha_crypto::Hash::new(&actual).to_string())
    );
    let dep = &report["subject"]["callees"][0];
    assert_eq!(dep["bytecode"], Value::Bool(true));
    assert_eq!(dep["proved"], Value::Bool(true));
    p.run(
        &["build", "--out", "app.to", "quad_caller.ko"],
        false,
        "E_VERIFY_",
    );
    p.edit("pool.ko", "result == amount * 2", "true");
    p.run(&build, false, "E_VERIFY_");
    assert_eq!(actual, fs::read(p.0.join("app.to")).unwrap());
}

#[test]
fn an_upgrade_cannot_inherit_a_fresh_deployment_proof() {
    let p = Project::new("upgrade");
    p.run(&["build", "--out", "prior.to", "old_rule.ko"], true, "");
    let fresh = p.report(&["--bytecode", "new_rule.ko"], true);
    assert_eq!(
        fresh["subject"]["invariant_scope"],
        Value::String("fresh_only".into())
    );
    p.run(&["build", "--out", "new.to", "new_rule.ko"], true, "");
    p.run(
        &[
            "build",
            "--upgrade-from",
            "prior.to",
            "--out",
            "new.to",
            "new_rule.ko",
        ],
        false,
        "retained state",
    );
    p.run(
        &["verify", "--upgrade-from", "prior.to", "new_rule.ko"],
        false,
        "retained state",
    );
    p.run(&["test", "new_rule.test.ko"], false, "retained state");
}
