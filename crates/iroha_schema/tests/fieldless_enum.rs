// Lint triggers somewhere in Encode/Decode

//! Fieldless enum schema tests.
use iroha_schema::prelude::*;
use norito::{Decode, Encode};

#[derive(IntoSchema, Encode, Decode)]
enum Foo {
    A,
    B,
    C,
    D,
}

#[test]
fn discriminant() {
    crate::schema_json::assert_full_schema("fieldless_enum", Foo::schema());
}
