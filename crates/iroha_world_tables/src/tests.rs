//! Wire identity, predecessor ownership and strict canonical input checks.

use super::*;
use mv::storage::StorageReadOnly;

const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

macro_rules! empty_tables {
    ($($field:ident: ($key:ty, $value:ty),)*) => {
        $(
            #[test]
            fn $field() {
                let table = Storage::<$key, $value>::decode_table(EMPTY).unwrap();
                assert_eq!(json::to_json(&table).unwrap(), EMPTY);
            }
        )*
    };
}

model_tables!(empty_tables);

type Sessions = Storage<u64, [u8; 32]>;

#[test]
fn restored_current_and_undo_survive_actual_replacement() {
    let original = Sessions::from_iter([(4, [1; 32]), (5, [2; 32])]);
    let mut block = original.block();
    block.insert(4, [3; 32]);
    block.remove(5);
    block.insert(6, [4; 32]);
    block.commit();

    let wire = json::to_json(&original).unwrap();
    let restored = Sessions::decode_table(&wire).unwrap();
    assert_eq!(json::to_json(&restored).unwrap(), wire);
    let current = restored.view();
    assert_eq!(current.get(&4), Some(&[3; 32]));
    assert_eq!(current.get(&5), None);
    assert_eq!(current.get(&6), Some(&[4; 32]));
    let previous = restored.block_and_revert();
    assert_eq!(previous.get(&4), Some(&[1; 32]));
    assert_eq!(previous.get(&5), Some(&[2; 32]));
    assert_eq!(previous.get(&6), None);
    assert_eq!(current.get(&4), Some(&[3; 32]));
}

#[test]
fn reject_noncanonical_bytes_and_preserve_parse_failures() {
    for raw in [
        r#"{"blocks":{},"revert":{}}"#,
        r#"{"revert":{}, "blocks":{}}"#,
    ] {
        assert!(json::from_str::<Sessions>(raw).is_ok());
        assert!(matches!(
            Sessions::decode_table(raw),
            Err(json::Error::Message(message)) if message == "snapshot field is not canonically encoded"
        ));
    }
    for raw in [
        r#"{"revert":{}}"#,
        r#"{"revert":{},"revert":{},"blocks":{}}"#,
        r#"{"revert":{"3":[]},"blocks":{}}"#,
        r#"{"revert":{},"blocks":{}}false"#,
    ] {
        let expected = json::from_str::<Sessions>(raw)
            .err()
            .expect("malformed field");
        let actual = Sessions::decode_table(raw)
            .err()
            .expect("restoration must reject malformed input");
        assert_eq!(
            std::mem::discriminant(&actual),
            std::mem::discriminant(&expected)
        );
        assert_eq!(actual.to_string(), expected.to_string());
    }
}
