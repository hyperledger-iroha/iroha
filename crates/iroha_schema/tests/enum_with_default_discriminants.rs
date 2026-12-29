//! Schema metadata test covering enums with implicit discriminants.

use iroha_schema::prelude::*;
use norito::{Decode, Encode};

#[derive(IntoSchema, Encode, Decode)]
enum Foo {
    Variant1(bool),
    Variant2(String),
    Variant3(Result<bool, String>),
    #[codec(skip)]
    _Variant4,
    Variant5(i32),
}

#[test]
fn default_discriminants() {
    crate::schema_json::assert_full_schema("default_discriminants", Foo::schema());
}
