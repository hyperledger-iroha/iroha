//! Initial deployment and replacement have different durable-state premises.

use super::{
    CompileRequest, ObligationKind, ObligationStatus, VerificationOptions, VerificationReport,
    describe, proved, session, verify,
};
use crate::{
    compiler::{CompilerMode, CompilerOptions},
    session::{CompilerSession, TestSourceUnit},
    verify::InvariantScope,
};

const SETTINGS: &str = r"seiyaku Settings {
    state bool enabled;
    invariant live(enabled);
    hajimari() { enabled = true; }
    view fn active() authorize(anyone) -> bool ensures(result) { enabled }
}";

fn upgrade(source: &str) -> VerificationReport {
    session()
        .verify(
            CompileRequest {
                source,
                source_name: Some("new_rule.ko"),
            },
            &VerificationOptions {
                upgrade: true,
                ..VerificationOptions::default()
            },
        )
        .unwrap_or_else(|diagnostics| panic!("{}", diagnostics.render_human()))
}

#[test]
fn fresh_initializer_cannot_justify_a_no_hook_replacement() {
    let fresh = proved(SETTINGS);
    assert_eq!(fresh.invariant_scope, InvariantScope::FreshOnly);
    assert!(
        fresh
            .assumptions
            .iter()
            .any(|line| line.contains("--upgrade-from"))
    );
    assert_eq!(
        fresh.to_json()["subject"]["invariant_scope"].as_str(),
        Some("fresh_only")
    );

    let retained = upgrade(SETTINGS);
    assert_eq!(retained.invariant_scope, InvariantScope::RetainedState);
    assert!(!retained.is_proved());
    assert!(
        retained.obligations().any(|(unit, item)| {
            unit.kind == "upgrade"
                && item.kind == Some(ObligationKind::Invariant)
                && item.status == ObligationStatus::Refuted
        }),
        "{}",
        describe(&retained)
    );

    let empty_hook = upgrade(&SETTINGS.replace("view fn", "kaizen() {} view fn"));
    assert_eq!(empty_hook.invariant_scope, InvariantScope::Kaizen);
    assert!(!empty_hook.is_proved());

    let repaired = upgrade(&SETTINGS.replace("view fn", "kaizen() { enabled = true; } view fn"));
    assert!(repaired.is_proved(), "{}", describe(&repaired));
    assert_eq!(repaired.invariant_scope, InvariantScope::Kaizen);
}

#[test]
fn no_hook_replacement_uses_only_durable_type_facts() {
    let typed = upgrade(
        "seiyaku Counter {
        state quantity total;
        invariant sane(total >= 0);
        hajimari() { total = 0; }
        view fn read() authorize(anyone) -> quantity { total }
    }",
    );
    assert!(typed.is_proved(), "{}", describe(&typed));
    assert!(typed.obligations().any(|(unit, _)| unit.kind == "upgrade"));

    let empty = "seiyaku Empty {
        state StateMap<int, int> rows;
        invariant nothing(sum(rows) == 0);
        view fn fetch(int k) authorize(anyone) -> int { rows.get(k).unwrap_or(0) }
    }";
    proved(empty);
    let retained = upgrade(empty);
    assert!(!retained.is_proved(), "{}", describe(&retained));
    assert!(
        retained.obligations().any(|(unit, item)| {
            unit.kind == "upgrade" && item.status != ObligationStatus::Proved
        })
    );
    assert_eq!(
        verify(&SETTINGS.replace("invariant live(enabled);", "")).invariant_scope,
        InvariantScope::None
    );
}

#[test]
fn rollback_keeps_the_hook_pending_and_still_checks_ensures() {
    let source = SETTINGS
        .replace("state bool", "error enum Reason { Retry = 1 } state bool")
        .replace(
            "view fn",
            "kaizen(bool fail) -> Result<(), Reason> {
            enabled = true;
            if fail { return Result::err(Reason::Retry); }
            Result::ok(())
        } view fn",
        );
    let success = upgrade(&source);
    assert!(success.is_proved(), "{}", describe(&success));
    let post = upgrade(&source.replace("Reason> {", "Reason> ensures(enabled) {"));
    assert!(
        post.obligations().any(|(_, item)| {
            item.kind == Some(ObligationKind::Ensures) && item.status != ObligationStatus::Proved
        }),
        "{}",
        describe(&post)
    );
    let rollback = upgrade(&source.replace("Result::ok(())", "Result::err(Reason::Retry)"));
    assert!(
        rollback.obligations().any(|(_, item)| {
            item.status == ObligationStatus::Unsupported && item.title.contains("always rolls back")
        }),
        "{}",
        describe(&rollback)
    );
}

#[test]
fn standalone_upgrade_fixture_checks_the_runtime_projection() {
    use crate::linker::{ModuleBuildGraph, SourceLinkRequest, SourceModuleUnit};
    let target = TestSourceUnit {
        source_name: "new_rule.ko".into(),
        source: SETTINGS.into(),
    };
    let tests = TestSourceUnit {
        source_name: "new_rule.test.ko".into(),
        source: r#"module NewRuleTests {
            koto_test { target: "./new_rule.ko" }
            fixture upgrade {
                state_set("enabled", false);
                upgrade_from("prior.to");
            }
            #[test(fixture = "upgrade")]
            fn retained_value_survives_upgrade() {
                let current = test::invoke_kotoage(kotoage: "active", arguments: {});
                test::assert_eq(actual: current, expected: false);
            }
        }"#
        .into(),
    };
    let options = CompilerOptions {
        mode: CompilerMode::Test,
        ..CompilerOptions::default()
    };
    let err = CompilerSession::new(options.clone())
        .build_test_sources(&target, std::slice::from_ref(&tests))
        .expect_err("invalid no-hook invariant");
    let reason = err.render_human();
    assert!(reason.contains("E_VERIFY_REFUTED"), "{reason}");

    let linked = SourceLinkRequest {
        root: SourceModuleUnit {
            source_name: target.source_name.clone(),
            source: target.source,
        },
        sources: vec![],
        imports: vec![],
        artifacts: vec![],
        packages: vec![],
    };
    let tests = SourceModuleUnit {
        source_name: tests.source_name,
        source: tests.source,
    };
    let err = ModuleBuildGraph::default()
        .build_test_project_with_sources(linked, &[tests], options, &target.source_name)
        .expect_err("standalone module must request the same proof in the linked frontend");
    let reason = err.render_human();
    assert!(reason.contains("E_VERIFY_REFUTED"), "{reason}");
}
