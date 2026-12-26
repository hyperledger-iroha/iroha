//! Exact decimal and quantity domains for quantified contract properties.

use super::{
    CompileRequest, ObligationKind, ObligationStatus, VerificationOptions, describe, not_proved,
    proved, seiyaku, session, verify,
};
use crate::{
    semantic::Type,
    verify::value::{SCALAR_SORT, Shaper, max_int, min_int, representable},
};
use kotodama_verify::{
    kernel::Obligation,
    model::Model,
    rational::{BigInt, Rational},
    term::{Arena, Poly},
};

/// Evaluate both polarities of the domain, so an inconclusive evaluation cannot pass.
fn check_domain(ty: &Type, cases: impl IntoIterator<Item = (Vec<BigInt>, bool)>) {
    let mut arena = Arena::new();
    let mut bound = Vec::new();
    let mut facts = Vec::new();
    Shaper {
        arena: &mut arena,
        facts: &mut facts,
    }
    .build(ty, &mut |arena, _| {
        let term = arena.bound(SCALAR_SORT);
        bound.push(term);
        Poly::term(term)
    })
    .expect("supported binder");
    let domain = arena.and(facts);
    for (values, expected) in cases {
        assert_eq!(bound.len(), values.len());
        let assignments = bound
            .iter()
            .copied()
            .zip(values.iter().cloned().map(|n| Poly::constant(n.into())))
            .collect();
        let admitted = arena.substitute(domain, &assignments);
        let excluded = arena.not(admitted);
        let check = |goal| {
            Model::default().refutes(
                &arena,
                &Obligation {
                    assumptions: vec![],
                    goal,
                },
            )
        };
        assert_eq!(check(admitted), !expected, "{values:?}");
        assert_eq!(check(excluded), expected, "{values:?}");
    }
}

#[test]
fn every_scale_has_exact_signed_mantissa_bounds() {
    for ty in [Type::Decimal, Type::Quantity] {
        let mut cases = Vec::new();
        for k in 0..=28 {
            let divisor = BigInt::from(10).pow(k);
            for mantissa in [min_int(), BigInt::from(0), max_int()] {
                for offset in [-1, 0, 1] {
                    let units = &mantissa * &divisor + BigInt::from(offset);
                    let valid = representable(&Rational::from(units.clone()))
                        && (ty == Type::Decimal || units >= BigInt::from(0));
                    cases.push((vec![units], valid));
                }
            }
        }
        check_domain(&ty, cases);
    }
}

#[test]
fn only_active_decimal_leaves_constrain_nested_binders() {
    let ty = Type::Option(Box::new(Type::List(
        Box::new(Type::Tuple(vec![Type::Decimal, Type::Quantity].into())),
        1,
    )));
    let valid = BigInt::from(10).pow(181);
    let invalid = &valid + BigInt::from(10).pow(27);
    let values =
        |some, len, price, amount| vec![BigInt::from(some), BigInt::from(len), price, amount];
    check_domain(
        &ty,
        [
            (values(0, 1, invalid.clone(), invalid.clone()), true),
            (values(1, 0, invalid.clone(), invalid.clone()), true),
            (values(1, 1, invalid.clone(), valid.clone()), false),
            (values(1, 1, valid.clone(), invalid), false),
            (values(1, 1, valid.clone(), -&valid), false),
            (values(1, 1, -&valid, valid.clone()), true),
        ],
    );
}

#[test]
fn decimal_witnesses_require_a_representable_mantissa_even_with_bytecode_validation() {
    for ty in ["decimal", "quantity"] {
        let source = format!(
            "seiyaku Step {{
                view fn base(bool increment) authorize(anyone) -> {ty}
                    ensures(exists({ty} price: price == (increment ? result + 0.1 : result)))
                {{ 1e153 }}
            }}"
        );
        let request = CompileRequest {
            source: &source,
            source_name: Some("step.ko"),
        };
        let report = session()
            .verify(
                request,
                &VerificationOptions {
                    bytecode: true,
                    emit_lean: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("the view itself is well typed");
        assert!(!report.is_proved(), "{}", describe(&report));
        assert!(
            report.obligations().any(|(_, item)| {
                item.kind == Some(ObligationKind::Ensures)
                    && matches!(
                        item.status,
                        ObligationStatus::Unknown | ObligationStatus::Refuted
                    )
            }),
            "{}",
            describe(&report)
        );
        assert_eq!(report.bytecode.unwrap().validated, 1);
        assert!(session().build(request).is_err());
        // A neighboring whole value fits, and so does the fractional increment
        // when the coefficient is one digit shorter.
        proved(&source.replace("0.1", "1.0"));
        proved(&source.replace("1e153", "1e152"));
    }
}

#[test]
fn universal_decimal_domains_exclude_only_unrepresentable_values() {
    for ty in ["decimal", "quantity"] {
        let members = format!(
            "view fn base() authorize(anyone) -> {ty}
                ensures(forall({ty} price: price != result + 0.1))
            {{ 1e153 }}"
        );
        proved(&seiyaku(&members));
        not_proved(&members.replace("1e153", "1e152"));
    }
}

#[test]
fn counterexamples_require_representable_inputs_and_individual_map_values() {
    for ty in ["decimal", "quantity"] {
        for expression in ["price", "prices.get(key).unwrap_or(0)", "sum(prices)"] {
            let source = seiyaku(&format!(
                "state StateMap<int, {ty}> prices;
                 view fn base({ty} price, int key) authorize(anyone) -> {ty}
                     ensures({expression} != result + 0.1)
                 {{ 1e153 }}"
            ));
            for (base, can_refute) in [("1e153", expression == "sum(prices)"), ("1e152", true)] {
                let report = verify(&source.replace("1e153", base));
                let item = report
                    .obligations()
                    .find(|(_, item)| item.kind == Some(ObligationKind::Ensures))
                    .expect("numeric postcondition")
                    .1;
                // Two distinct rows may contribute 1e153 and 0.1 to a sum.
                // No single typed input or stored price can equal that sum.
                if can_refute {
                    assert_eq!(
                        item.status,
                        ObligationStatus::Refuted,
                        "{}",
                        describe(&report)
                    );
                    assert!(!item.counterexample.is_empty());
                } else {
                    assert_eq!(
                        item.status,
                        ObligationStatus::Unknown,
                        "{}",
                        describe(&report)
                    );
                    assert!(item.counterexample.is_empty());
                    assert!(
                        item.detail
                            .as_deref()
                            .is_some_and(|s| s.contains("unrepresentable"))
                    );
                }
            }
        }
    }
}
