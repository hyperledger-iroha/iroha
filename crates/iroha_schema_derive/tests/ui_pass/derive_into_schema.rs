//! Exercise the schema derives on concrete and generic types.
use iroha_schema::IntoSchema;
#[derive(IntoSchema)]
pub struct Foo1<T> {
    _value1: T,
}
#[derive(IntoSchema)]
pub struct Foo2<T, K> {
    _value1: T,
    _value2: K,
}
#[derive(IntoSchema)]
pub struct Foo3<T: Clone> {
    _value1: T,
}
#[derive(IntoSchema)]
pub struct Foo4<T: iroha_schema::IntoSchema> {
    _value1: T,
}
#[derive(IntoSchema)]
pub struct Foo5<T: IntoSchema> {
    _value1: T,
}
#[derive(IntoSchema)]
#[schema(transparent)]
pub struct AutoTransparent(u32);
#[derive(IntoSchema)]
#[schema(transparent = "String")]
pub struct FakeString {}
#[derive(IntoSchema)]
pub enum Enum {
    Zero,
    One,
    #[codec(index = 42)]
    FortyTwo,
}
pub trait Trait {
    type Assoc;
}
#[derive(IntoSchema)]
pub struct WithComplexGeneric<T: Trait> {
    _value: T::Assoc,
}
#[derive(IntoSchema)]
pub struct WithRequiredJsonOption {
    #[norito(required)]
    value: Option<u32>,
}
#[derive(iroha_schema::TypeId)]
struct Marker<T>(std::marker::PhantomData<T>);

#[derive(IntoSchema)]
struct Buffer<'a, const N: usize>
where
    'a: 'static,
{
    _bytes: [u8; N],
    #[codec(skip)]
    _lifetime: core::marker::PhantomData<&'a ()>,
}

impl Trait for u8 {
    type Assoc = u32;
}

#[derive(IntoSchema)]
pub enum Tree<T: Trait> {
    Leaf(T),
    Branch(Vec<(Tree<T>, T::Assoc)>),
    #[codec(skip)]
    Cache(std::marker::PhantomData<T>),
}

#[derive(IntoSchema)]
#[schema(bounds = "T: IntoSchema")]
pub enum ExplicitBounds<T> {
    Cached {
        #[norito(default, rename = "wire-key")]
        value: T,
        #[codec(skip)]
        cache: std::marker::PhantomData<T>,
    },
}

pub fn main() {
    assert_eq!(<Marker<u8> as iroha_schema::TypeId>::id(), "Marker<u8>");
    let tree = Tree::<u8>::schema();
    assert!(tree.contains_key::<Vec<(Tree<u8>, u32)>>());
    assert!(ExplicitBounds::<u8>::schema().contains_key::<u8>());
    let schema = Buffer::<'static, 3>::schema();
    assert!(schema.contains_key::<Buffer<'static, 3>>());
    assert!(schema.contains_key::<[u8; 3]>());
}
