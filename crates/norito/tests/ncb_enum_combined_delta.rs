//! Targeted test: enum NCB with both id-delta and code-delta enabled on a modular Code pattern.
use super::ncb_enum::assert_enum_rows;
use norito::columnar as ncb;
#[test]
fn enum_combined_delta_modular_codes_roundtrip() {
    let rows: Vec<_> = (0..128u64)
        .map(|i| {
            let payload = if i % 4 == 0 {
                ncb::EnumBorrow::Name("user")
            } else {
                ncb::EnumBorrow::Code((1000 + i % 16) as u32)
            };
            (i, payload, i % 5 == 0)
        })
        .collect();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view combined deltas");
    assert_enum_rows(&view, &rows);
}
