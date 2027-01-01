//! Streaming canonical validation against the maintained semantic writer oracle.

use super::*;
use crate::json::JsonDeserialize as _;

fn check(source: &str) -> Result<(), Error> {
    validate_canonical_json_with_buffer(source, |length| Ok(vec![0_u8; length]))
}

#[test]
fn canonical_streaming_matches_the_original_parser_and_writer() {
    for source in [
        "null",
        "true",
        "false",
        "0",
        "-0",
        "-0.0",
        "1.0",
        "1e0",
        "1E+0",
        "1e-8",
        "18446744073709551616",
        "340282366920938463463374607431768211455",
        "-9223372036854775808",
        "-9223372036854775809",
        "1e999",
        "01",
        "1.",
        r#""plain""#,
        r#""é😀""#,
        r#""\u00e9""#,
        r#""\/""#,
        r#""\n\t\r\b\f\\\"""#,
        r#""\u0000""#,
        r#""\u001f""#,
        r#""\u001F""#,
        r#""\ud83d\ude00""#,
        r#"[]"#,
        r#"{}"#,
        r#"[1,true,{"a":"x","b":[null]}]"#,
        r#"{"a":1,"b":2}"#,
        r#"{"b":2,"a":1}"#,
        r#"{"a":1,"a":2}"#,
        r#"{"\u0061":1}"#,
        r#"{"a":1, "b":2}"#,
        " null",
        "null ",
        "null true",
        "[1,]",
        "{",
        r#"{"a" 1}"#,
        r#""\ud800""#,
    ] {
        let expected = super::super::parse_value(source)
            .and_then(|value| {
                let written = super::super::to_json_bounded(&value, 1 << 20)
                    .map_err(|error| Error::from_decode_resource(error.into_core_error()));
                super::super::drop_json_value_iteratively(value);
                written
            })
            .is_ok_and(|canonical| canonical == source);
        assert_eq!(check(source).is_ok(), expected, "{source}");
    }
}

#[test]
fn original_structural_depth_boundary_is_preserved_without_a_value_tree() {
    let maximum = super::super::MAX_JSON_VALUE_NESTING_DEPTH;
    let valid = format!("{}null{}", "[".repeat(maximum - 1), "]".repeat(maximum - 1));
    let invalid = format!("[{valid}]");
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            assert!(check(&valid).is_ok());
            assert!(matches!(
                check(&invalid),
                Err(Error::NestingDepthExceeded { .. })
            ));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[derive(Debug)]
enum Failure {
    Json(Error),
    Allocation(iroha_allocation::ChargedBufferError),
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Json(error)
    }
}
struct Text(iroha_allocation::ChargedBuffer<u8>);
impl AsRef<[u8]> for Text {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
impl AsMut<[u8]> for Text {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.as_mut_slice()
    }
}

fn funded(source: &str, pool: &iroha_allocation::AllocationBudget) -> Result<(), Failure> {
    validate_canonical_json_with_buffer(source, |length| {
        let mut text =
            iroha_allocation::ChargedBuffer::new(length, pool).map_err(Failure::Allocation)?;
        for _ in 0..length {
            text.push_reserved(0);
        }
        Ok(Text(text))
    })
}

#[test]
fn scratch_is_original_pool_owned_and_refunds_on_valid_and_invalid_documents() {
    let pool = iroha_allocation::AllocationBudget::new(0);
    assert!(matches!(
        funded(r#""text""#, &pool),
        Err(Failure::Allocation(
            iroha_allocation::ChargedBufferError::Admission(_)
        ))
    ));
    assert_eq!(pool.reserved_bytes(), 0);
    pool.set_limit_bytes(1024);
    for source in [
        r#"{"a":"text","b":"next"}"#,
        r#"{"\u0061":"text"}"#,
        r#"{"b":"text","a":"next"}"#,
    ] {
        match funded(source, &pool) {
            Ok(()) => assert!(check(source).is_ok()),
            Err(Failure::Json(error)) => assert!(error.to_string().contains("canonical")),
            Err(error) => panic!("unexpected funded failure: {error:?}"),
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn logical_refusal_keeps_original_attempt_identity_and_saved_replay_is_invalid() {
    use crate::core::{DecodeAttemptErrorKind, classify_decode_attempt};
    let zero = crate::core::DecodeBudgetContext::new(crate::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    let mut seen = None;
    let attempt = zero
        .with(|| {
            classify_decode_attempt(|| {
                check(r#""text""#).map_err(|error| {
                    let Error::ScopedDecodeResource(origin) = &error else {
                        panic!("original scope: {error:?}")
                    };
                    seen = Some(origin.clone());
                    error.into_core_error()
                })
            })
        })
        .unwrap_err();
    assert_eq!(attempt.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    let crate::Error::ScopedDecodeResource(origin) =
        attempt.into_local_refusal().unwrap().into_error()
    else {
        panic!("original identity lost")
    };
    assert_eq!(Some(&origin), seen.as_ref());
    let replay = zero
        .with(|| {
            classify_decode_attempt(|| {
                let _ = check(r#""fresh""#).unwrap_err();
                Err::<(), _>(crate::Error::ScopedDecodeResource(origin))
            })
        })
        .unwrap_err();
    assert_eq!(replay.kind(), DecodeAttemptErrorKind::Invalid);
    assert!(check(r#""text""#).is_ok());
}

#[test]
fn array_destination_uses_exact_ordinary_cursor_and_refusal_before_elements() {
    for source in ["[]", "[1,2]", " [1, 2] ", "[1,]", "[1 2]", "[", "{}"] {
        let mut ordinary = Parser::new(source);
        let expected = ordinary.parse_array::<u64>();
        let mut admitted = Parser::new(source);
        let actual: Result<Vec<u64>, Error> = admitted.parse_array_with(
            |count| Ok(Vec::with_capacity(count)),
            u64::json_deserialize,
            Vec::push,
        );
        assert_eq!(
            actual.as_ref().map_err(ToString::to_string),
            expected.as_ref().map_err(ToString::to_string),
            "{source}"
        );
        assert_eq!(admitted.position(), ordinary.position(), "{source}");
    }
    let mut parser = Parser::new("[1,2]");
    let error: Result<Vec<u64>, Error> = parser.parse_array_with(
        |count| {
            assert_eq!(count, 2);
            Err(Error::UnsupportedFeature("original destination refusal"))
        },
        |_| panic!("no element may be parsed before destination admission"),
        Vec::push,
    );
    assert!(matches!(
        error,
        Err(Error::UnsupportedFeature("original destination refusal"))
    ));
}

fn check_with(source: &str, charges: EntryCharges) -> Result<(), Error> {
    let mut comparison = Comparison {
        source: source.as_bytes(),
        position: 0,
        equal: true,
    };
    validate_value(
        &mut Parser::new(source),
        &mut comparison,
        &mut |length| Ok::<_, Error>(vec![0_u8; length]),
        charges,
    )
}

#[test]
fn nesting_does_not_multiply_the_bytes_scanned() {
    use super::super::preflight::PREFIX_BYTES_SCANNED;

    let wrappers = super::super::MAX_JSON_VALUE_NESTING_DEPTH - 2;
    let payload = format!("[{}1]", "1,".repeat(8 * 1024));
    // Sixty-four empty siblings fill a fixed count window at every level.
    let siblings = "[],".repeat(super::super::preflight::COUNT_SLOTS);
    let arrays = format!(
        "{}{payload}{}",
        format!("[{siblings}").repeat(wrappers),
        "]".repeat(wrappers)
    );
    let objects = format!(
        "{}{payload}{}",
        r#"{"k":"#.repeat(wrappers),
        "}".repeat(wrappers)
    );
    let ample = crate::DecodeLimits::new(1 << 20, 1 << 20, 1 << 20, 1 << 20, 64);
    for source in [arrays, objects] {
        for limits in [None, Some(ample)] {
            PREFIX_BYTES_SCANNED.set(0);
            match limits {
                None => check(&source).unwrap(),
                Some(limits) => {
                    crate::core::with_decode_limits_scope(limits, || check(&source)).unwrap();
                }
            }
            assert_eq!(PREFIX_BYTES_SCANNED.get(), source.len());
        }
    }
}

/// Small documents, most of them canonical. The others have unordered or repeated keys,
/// a number out of range, or one byte removed.
fn random_documents(count: usize) -> Vec<String> {
    fn value(draw: &mut impl FnMut(usize) -> usize, depth: usize, out: &mut String) {
        match draw(if depth == 0 { 6 } else { 16 }) {
            0 | 1 => out.push('7'),
            2 | 3 => out.push_str(r#""xy""#),
            4 => out.push_str(r#""\n""#),
            5 => out.push_str(if draw(8) == 0 { "1e999" } else { "true" }),
            6..=10 => {
                out.push('[');
                for index in 0..draw(4) {
                    if index != 0 {
                        out.push(',');
                    }
                    value(draw, depth - 1, out);
                }
                out.push(']');
            }
            _ => {
                out.push('{');
                let mut separator = "";
                for key in ["\\u0001", "a", "b"] {
                    if draw(2) == 0 {
                        let key = if draw(16) == 0 { "a" } else { key };
                        out.push_str(&format!("{separator}\"{key}\":"));
                        separator = ",";
                        value(draw, depth - 1, out);
                    }
                }
                out.push('}');
            }
        }
    }

    // xorshift64, so a failure names a reproducible document.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut draw = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound as u64).unwrap()
    };
    (0..count)
        .map(|_| {
            let mut document = String::new();
            value(&mut draw, 4, &mut document);
            if draw(8) == 0 {
                document.remove(draw(document.len()));
            }
            document
        })
        .collect()
}

#[test]
fn deferred_entry_charges_keep_every_budget_total_and_refusal() {
    use crate::core::{active_decode_limits_remaining, with_decode_limits_scope};

    let mut documents = [
        "[]",
        "7",
        r#""text""#,
        "[1,2,3]",
        r#"{"a":[1,[],{}],"b":{"c":"xy","\u0001":"\n"}}"#,
        r#"[[[1,2],[3]],[["ab"]],{"k":[4,5,6,7]}]"#,
        r#"{"b":1,"a":2}"#,
        r#"[[1,2],[3,4 ]]"#,
        "[[1,],2]",
        "[[1,2],[3}]",
        r#"{"a":[1,2],"b":[1,2,"\ud800"]}"#,
    ]
    .map(str::to_owned)
    .to_vec();
    documents.extend(random_documents(300));
    let mut plans = [0_usize; 2];
    for source in documents.iter().map(String::as_str) {
        for sequence in [0, 1, 2, 3, 4, 99] {
            for elements in [0, 3, 7, 11, 99] {
                for bytes in [0, 5, 11, 14, 17, 99] {
                    let limits = crate::DecodeLimits::new(sequence, 99, elements, bytes, 64);
                    let observe = |run: &dyn Fn() -> Result<(), Error>| {
                        with_decode_limits_scope(limits, || {
                            let result = run().map_err(|error| error.to_string());
                            (result, active_decode_limits_remaining())
                        })
                    };
                    let planned = observe(&|| {
                        let charges = EntryCharges::plan(&mut Parser::new(source))?;
                        check_with(source, charges)
                    });
                    let original = observe(&|| check_with(source, EntryCharges::Opening));
                    // An invalid document may stop before its open containers are charged.
                    assert_eq!(planned.0, original.0, "{source} under {limits:?}");
                    if original.0.is_ok() {
                        assert_eq!(planned.1, original.1, "{source} under {limits:?}");
                        let deferred = observe(&|| check_with(source, EntryCharges::Closing));
                        assert_eq!(deferred, original, "{source} under {limits:?}");
                    }
                    let plan = with_decode_limits_scope(limits, || {
                        EntryCharges::plan(&mut Parser::new(source))
                    });
                    if let Ok(plan) = plan {
                        plans[usize::from(plan == EntryCharges::Closing)] += 1;
                    }
                }
            }
        }
    }
    assert!(plans.iter().all(|&count| count > 100), "{plans:?}");
}
