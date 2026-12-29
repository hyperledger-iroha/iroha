//! `IntoSchema` derive tests for named fields.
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
    crate::schema_json::assert_full_schema("named_fields", Command::schema());
}
