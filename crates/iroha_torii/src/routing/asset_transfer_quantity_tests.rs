use super::exact_asset_transfer_amount;
#[test]
fn exact_asset_transfer_amount_accepts_only_positive_canonical_quantity_text() {
    for valid in ["1", "1.25", "0.0000000000000000000000000001"] {
        let quantity = exact_asset_transfer_amount(valid).unwrap();
        assert_eq!(quantity.to_string(), valid);
    }
    for invalid in [
        "",
        "0",
        "-1",
        "+1",
        "01",
        "1.0",
        "1e0",
        " 1",
        "1 ",
        "0.00000000000000000000000000001",
        "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042048",
    ] {
        assert!(exact_asset_transfer_amount(invalid).is_err());
    }
}
