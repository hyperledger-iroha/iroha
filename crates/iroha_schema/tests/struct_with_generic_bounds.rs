//! `IntoSchema` derive tests for generic bounds.
use iroha_schema::IntoSchema;

#[derive(iroha_schema::IntoSchema)]
struct Foo<V> {
    _value: Option<V>,
}

#[test]
fn check_generic() {
    crate::schema_json::assert_full_schema("generic_bounds", Foo::<bool>::schema());
}
