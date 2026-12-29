//! Schema metadata tests for floating-point primitives.

use iroha_schema::prelude::*;

#[derive(IntoSchema)]
#[allow(dead_code)]
struct FloatFields {
    sample32: f32,
    sample64: f64,
}

#[test]
fn float_primitives_have_explicit_schema_metadata() {
    crate::schema_json::assert_full_schema("float_primitives", FloatFields::schema());
}
