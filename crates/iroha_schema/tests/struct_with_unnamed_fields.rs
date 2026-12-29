//! Schema metadata test for tuple structs and unnamed field handling.

use iroha_schema::prelude::*;
use norito::{Decode, Encode};

#[derive(IntoSchema, Encode, Decode)]
struct Command(String, Vec<String>, #[codec(skip)] bool);

#[test]
fn unnamed() {
    crate::schema_json::assert_full_schema("unnamed_fields", Command::schema());
}
