//! `IntoSchema` derive tests for named fields.
use crate::common::{assert_schema, entry};
use iroha_schema::prelude::*;
use norito::{Decode, Encode};
#[derive(IntoSchema, Encode, Decode)]
struct Command {
    executable: String,
    args: Vec<String>,
    #[codec(skip)]
    mock: bool,
    num: i32,
}
#[test]
fn named_fields() {
    assert_schema::<Command>(
        "named.named_fields",
        &[
            entry::<String>("String"),
            entry::<Vec<String>>("Vec<String>"),
            entry::<i32>("i32"),
            entry::<Command>("Command"),
        ],
    );
}

#[test]
fn derived_field_descriptors_preserve_identifiers_and_generic_types() {
    #[derive(IntoSchema)]
    #[expect(dead_code, reason = "only field metadata is inspected")]
    struct Names<T> {
        r#type: T,
        café: T,
    }

    let schema = Names::<u16>::schema();
    let Some(iroha_schema::Metadata::Struct(fields)) = schema.get::<Names<u16>>() else {
        panic!("expected named fields");
    };
    let id = core::any::TypeId::of::<u16>();
    assert_eq!(
        fields
            .declarations
            .iter()
            .map(|field| (field.name.as_str(), field.ty))
            .collect::<Vec<_>>(),
        [("r#type", id), ("café", id)]
    );
}
