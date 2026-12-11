//! Checked tagged writers handle uninhabited enums and zero-field tuple variants.
#[derive(norito::derive::JsonSerialize)]
#[norito(tag = "kind", content = "body")]
enum Uninhabited {}

#[derive(norito::derive::JsonSerialize)]
#[norito(tag = "kind", content = "body")]
enum EmptyTuple {
    Empty(),
}
fn main() {
    fn assert_writer<T: norito::json::JsonSerialize>() {}
    assert_writer::<Uninhabited>();

    let value = EmptyTuple::Empty();
    let ordinary = norito::json::to_json(&value).expect("ordinary empty tuple variant");
    assert_eq!(ordinary, r#"{"kind":"Empty","body":null}"#);
    assert_eq!(
        norito::json::to_json_bounded(&value, ordinary.len()),
        Ok(ordinary)
    );
}
