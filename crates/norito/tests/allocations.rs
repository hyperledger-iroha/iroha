//! Allocation budgets for derived named and tuple structs.
use iroha_schema::IntoSchema;
use norito::core::{NoritoSerialize, SerializePayload, serialize_to_buffer, to_bytes};

use super::allocations_during;

#[derive(IntoSchema, NoritoSerialize)]
#[repr(C)]
struct Named {
    x: u32,
    y: u64,
}
#[derive(IntoSchema, NoritoSerialize)]
#[repr(C)]
struct Tuple(u32, u64);

fn assert_allocation_budget(warm: &dyn SerializePayload, value: &dyn SerializePayload) {
    // Initialize tables before measuring. Include the output buffer in the budget.
    to_bytes(&0u8).unwrap();
    serialize_to_buffer(warm, &mut Vec::with_capacity(64)).unwrap();
    let calls = allocations_during(|| {
        let mut buf = Vec::with_capacity(128);
        serialize_to_buffer(value, &mut buf).unwrap();
    });
    assert!(calls <= 4, "unexpected allocations: {calls}");
}

#[test]
fn named_struct_no_extra_allocations() {
    assert_allocation_budget(&Named { x: 0, y: 0 }, &Named { x: 1, y: 2 });
}

#[test]
fn tuple_struct_no_extra_allocations() {
    assert_allocation_budget(&Tuple(0, 0), &Tuple(1, 2));
}
