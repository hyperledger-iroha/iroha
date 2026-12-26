//! NCB enum large dataset fixture and view checks.
#![cfg(feature = "json")]
use super::ncb_enum::{assert_enum_rows, assert_hex_fixture};
use norito::columnar as ncb;
#[test]
fn ncb_enum_offsets_id_code_delta_large_fixture() {
    use ncb::EnumBorrow;
    // Recreate the dataset used by the fixture
    let n = 300usize;
    let mut rows: Vec<(u64, EnumBorrow<'_>, bool)> = Vec::with_capacity(n);
    let mut id = 1u64;
    let mut code = 100u32;
    for i in 0..n {
        let flag = i % 5 == 0;
        if i % 3 == 0 {
            let name = match i % 4 {
                0 => "aa",
                1 => "bbb",
                2 => "cccc",
                _ => "d",
            };
            rows.push((id, EnumBorrow::Name(name), flag));
        } else {
            rows.push((id, EnumBorrow::Code(code), flag));
            code = code.wrapping_add((i % 7 + 1) as u32);
        }
        id = id.wrapping_add((i % 9 + 1) as u64);
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    assert_hex_fixture("tests/data/enum_offsets_id_code_delta_large.hex", &bytes);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}
