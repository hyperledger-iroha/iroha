//! Exercise independent document, arena, and user lifetimes through the complete derive.
use core::marker::PhantomData;
use norito::json::{Arena, FastFromJson, TapeWalker};

trait Family {
    type Item;
}
struct U64Family;
impl Family for U64Family {
    type Item = u64;
}
trait Bound {}
impl<T> Bound for &T {}

#[derive(norito::derive::JsonDeserialize)]
struct Envelope<'__norito_json, '__norito_arena, T: Family, const N: usize>
where
    for<'___norito_json> &'___norito_json T: Bound,
{
    item: T::Item,
    #[norito(skip)]
    marker: PhantomData<(&'__norito_json T, &'__norito_arena [(); N])>,
}

fn decode<'doc, 'arena, V: for<'any> FastFromJson<'any>>(
    input: &'doc str,
    arena: &'arena mut Arena,
) -> (V, usize) {
    let mut walker = TapeWalker::new(input);
    let value = V::parse(&mut walker, arena).unwrap();
    (value, walker.raw_pos())
}

fn main() {
    let input = String::from(r#"{"item":17}   true"#);
    let mut arena = Arena::new();
    let (value, offset): (Envelope<'static, 'static, U64Family, 16>, _) =
        decode(&input, &mut arena);
    drop(input);
    drop(arena);
    assert_eq!(value.item, 17);
    assert_eq!(offset, 11);
}
