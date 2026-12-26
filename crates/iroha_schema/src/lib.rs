//! Describe Rust types and their stored references for schema generation.

use core::{any::TypeId as RustTypeId, num::NonZero, ops::RangeInclusive};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::Arc,
};

pub use iroha_schema_derive::*;

/// An entry in the schema map
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MetaMapEntry {
    /// A unique identifier of the type
    pub type_id: String,
    /// The name under which the type is exposed in the schema
    pub type_name: String,
    /// Details about the type representation
    pub metadata: Metadata,
}
/// Helper struct for building a full schema
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MetaMap(pub(crate) BTreeMap<RustTypeId, MetaMapEntry>);
impl PartialEq<BTreeMap<RustTypeId, MetaMapEntry>> for MetaMap {
    fn eq(&self, other: &BTreeMap<RustTypeId, MetaMapEntry>) -> bool {
        self.0.eq(other)
    }
}
impl MetaMap {
    /// Create an empty schema map.
    #[must_use]
    pub const fn new() -> MetaMap {
        Self(BTreeMap::new())
    }
    /// Return whether `K` has registered metadata.
    pub fn contains_key<K: 'static>(&self) -> bool {
        self.0.contains_key(&RustTypeId::of::<K>())
    }
    /// Remove a key-value pair from the map.
    pub fn remove<K: IntoSchema>(&mut self) -> bool {
        self.0.remove(&RustTypeId::of::<K>()).is_some()
    }
    /// Insert or replace the metadata for `K`. Returns true for a new key.
    #[inline]
    pub fn insert<K: IntoSchema>(&mut self, metadata: Metadata) -> bool {
        self.insert_with(RustTypeId::of::<K>(), K::id, K::type_name, metadata)
    }

    /// Register a transparent wrapper under its own identity using the inner metadata.
    ///
    /// Existing entries are left alone. If the inner type has no stored metadata,
    /// the wrapper also stays absent.
    pub fn register_transparent<Wrapper: IntoSchema, Inner: IntoSchema>(&mut self) {
        if self.contains_key::<Wrapper>() {
            return;
        }
        if !self.contains_key::<Inner>() {
            Inner::update_schema_map(self);
        }
        if let Some(metadata) = self.get::<Inner>() {
            self.insert::<Wrapper>(metadata.clone());
        }
    }

    // Share entry construction and replacement cleanup across schema types.
    // Each owner still supplies its identifiers in declaration order.
    #[inline(never)]
    fn insert_with(
        &mut self,
        key: RustTypeId,
        id: fn() -> Ident,
        type_name: fn() -> Ident,
        metadata: Metadata,
    ) -> bool {
        let entry = MetaMapEntry {
            type_id: id(),
            type_name: type_name(),
            metadata,
        };
        self.0.insert(key, entry).is_none()
    }
    /// Borrow the metadata registered for `K`.
    pub fn get<K: 'static>(&self) -> Option<&Metadata> {
        self.get_entry(RustTypeId::of::<K>())
            .map(|entry| &entry.metadata)
    }
    /// Resolve a Rust type reference from [`Metadata`] to its registered entry.
    ///
    /// Use the entry's `type_id` or `type_name` when writing a schema. The Rust
    /// [`core::any::TypeId`] itself is local to the running program.
    #[must_use]
    pub fn get_entry(&self, rust_type: RustTypeId) -> Option<&MetaMapEntry> {
        self.0.get(&rust_type)
    }
    /// Iterate over all registered schema entries.
    pub fn iter(&self) -> impl Iterator<Item = (&RustTypeId, &MetaMapEntry)> {
        self.0.iter()
    }
}
impl IntoIterator for MetaMap {
    type Item = (RustTypeId, MetaMapEntry);
    type IntoIter = btree_map::IntoIter<RustTypeId, MetaMapEntry>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
// NOTE: Using `ConstString` here would avoid heap allocations for static
// identifiers, but that type lives in `iroha_primitives` which already depends
// on this crate. Switching would introduce a cyclic dependency.  Until the
// crates are reorganized (see issue #3943), we keep `Ident` as `String`.
/// Identifier of the type
pub type Ident = String;
/// Globally unique type identifier
///
/// No critical code should rely on this trait unless a test
/// is devised that can prove that all impls are unique
pub trait TypeId: 'static {
    /// Return unique type id
    fn id() -> Ident;
}
/// `IntoSchema` trait
pub trait IntoSchema: TypeId {
    /// Name under which a type is represented in the schema
    fn type_name() -> Ident;
    /// Insert descriptions of types referenced by [`Self`]
    fn update_schema_map(metamap: &mut MetaMap);
    /// Remove description of types referenced by [`Self`]
    fn remove_from_schema(metamap: &mut MetaMap) -> bool
    where
        Self: Sized,
    {
        metamap.remove::<Self>()
    }
    /// Return schema map of types referenced by [`Self`]
    #[must_use]
    fn schema() -> MetaMap {
        let mut map = MetaMap::new();
        Self::update_schema_map(&mut map);
        map
    }
}
/// Schema of the fields of one composite enum variant, generated by [`IntoSchema`].
/// The discriminant identifies the variant within its owning enum.
pub trait EnumPayload<const DISCRIMINANT: u32>: IntoSchema {
    /// Declaration name of the variant, independent of its serialized tag.
    fn variant_name() -> &'static str;
    /// Register the variant's ordered fields and all types they reference.
    fn update_payload_schema(map: &mut MetaMap);
}

/// Schema identity for a composite enum variant's fields.
///
/// This is metadata only: it adds no wrapper to the encoded enum. Tuple fields
/// retain their order; named fields retain both their names and declaration order.
#[derive(Debug)]
pub struct EnumVariantPayload<T, const DISCRIMINANT: u32>(core::marker::PhantomData<T>);

impl<T, const D: u32> Copy for EnumVariantPayload<T, D> {}
impl<T, const D: u32> Clone for EnumVariantPayload<T, D> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: EnumPayload<D>, const D: u32> TypeId for EnumVariantPayload<T, D> {
    fn id() -> Ident {
        format!("{}::{}", T::id(), T::variant_name())
    }
}
impl<T: EnumPayload<D>, const D: u32> IntoSchema for EnumVariantPayload<T, D> {
    fn type_name() -> Ident {
        format!("{}::{}", T::type_name(), T::variant_name())
    }

    fn update_schema_map(map: &mut MetaMap) {
        if !map.contains_key::<Self>() {
            T::update_payload_schema(map);
        }
    }
}
/// Applicable for types that represents decimal place of fixed point
pub trait DecimalPlacesAware: 'static {
    /// decimal places of fixed point
    fn decimal_places() -> u32;
}
/// Metadata
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Metadata {
    /// Structure with named fields
    Struct(NamedFieldsMeta),
    /// Unnamed structure
    Tuple(UnnamedFieldsMeta),
    /// Enum
    Enum(EnumMeta),
    /// Integer
    Int(IntMode),
    /// Floating-point number
    Float(FloatMode),
    /// String
    String,
    /// Bool
    Bool,
    /// Number with fixed decimal precision
    FixedPoint(FixedMeta),
    /// Array
    Array(ArrayMeta),
    /// Vector with type
    Vec(VecMeta),
    /// Associative array
    Map(MapMeta),
    /// Option with type
    Option(RustTypeId),
    /// Result
    Result(ResultMeta),
    /// A bitmap: integer where bits have a specific meaning
    Bitmap(BitmapMeta),
}
impl Metadata {
    /// Visit each directly referenced type in declaration order, including repeated
    /// references. The accompanying description identifies the slot in diagnostics.
    ///
    /// This walks only stored metadata, so cycles and phantom parameters need no
    /// special handling.
    pub fn for_each_reference(&self, mut visit: impl FnMut(RustTypeId, core::fmt::Arguments<'_>)) {
        match self {
            Self::Struct(fields) => {
                for field in &fields.declarations {
                    visit(field.ty, format_args!("field `{}`", field.name));
                }
            }
            Self::Tuple(tuple) => {
                for (index, &ty) in tuple.types.iter().enumerate() {
                    visit(ty, format_args!("tuple field {index}"));
                }
            }
            Self::Enum(variants) => {
                for variant in &variants.variants {
                    if let Some(ty) = variant.ty {
                        visit(ty, format_args!("enum variant `{}`", variant.tag));
                    }
                }
            }
            Self::FixedPoint(fixed) => visit(fixed.base, format_args!("fixed-point base")),
            Self::Array(array) => visit(array.ty, format_args!("array element")),
            Self::Vec(vector) => visit(vector.ty, format_args!("Vec element")),
            Self::Map(map) => {
                visit(map.key, format_args!("map key"));
                visit(map.value, format_args!("map value"));
            }
            Self::Option(ty) => visit(*ty, format_args!("Option value")),
            Self::Result(result) => {
                visit(result.ok, format_args!("Result ok"));
                visit(result.err, format_args!("Result err"));
            }
            Self::Bitmap(bitmap) => visit(bitmap.repr, format_args!("bitmap repr")),
            Self::Int(_) | Self::Float(_) | Self::String | Self::Bool => {}
        }
    }

    /// Build named metadata from a derive's ordered field names and identities.
    #[doc(hidden)]
    #[must_use]
    pub fn named_fields(fields: &[(&str, RustTypeId)]) -> Self {
        Self::Struct(NamedFieldsMeta {
            declarations: fields
                .iter()
                .map(|&(name, ty)| Declaration {
                    name: name.to_owned(),
                    ty,
                })
                .collect(),
        })
    }

    /// Build enum metadata from the derive's tags, wire discriminants and optional payloads.
    #[doc(hidden)]
    #[must_use]
    pub fn enum_variants(variants: &[(&str, u32, Option<RustTypeId>)]) -> Self {
        Self::Enum(EnumMeta {
            variants: variants
                .iter()
                .map(|&(tag, discriminant, ty)| EnumVariant {
                    tag: tag.to_owned(),
                    discriminant,
                    ty,
                })
                .collect(),
        })
    }
}
/// Array metadata
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayMeta {
    /// Type
    pub ty: RustTypeId,
    /// Length
    pub len: u128,
}
/// Vector metadata
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VecMeta {
    /// Type
    pub ty: RustTypeId,
}
/// Named fields
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NamedFieldsMeta {
    /// Fields
    pub declarations: Vec<Declaration>,
}
/// Field
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Declaration {
    /// Field name
    pub name: String,
    /// Type
    pub ty: RustTypeId,
}
/// Unnamed fields
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnnamedFieldsMeta {
    /// Field types
    pub types: Vec<RustTypeId>,
}
/// Enum metadata
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumMeta {
    /// Enum variants
    pub variants: Vec<EnumVariant>,
}
/// Enum variant
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumVariant {
    /// Enum variant name
    pub tag: String,
    /// Its canonical Norito `u32` discriminant (or identifier).
    pub discriminant: u32,
    /// Its type
    pub ty: Option<RustTypeId>,
}
/// Result variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResultMeta {
    /// Ok type
    pub ok: RustTypeId,
    /// Err type
    pub err: RustTypeId,
}
/// Map variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapMeta {
    /// Key type
    pub key: RustTypeId,
    /// Value type
    pub value: RustTypeId,
}
/// Fixed metadata
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedMeta {
    /// Base type
    pub base: RustTypeId,
    /// Decimal places
    pub decimal_places: u32,
}
/// Integer mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntMode {
    /// Fixed width
    FixedWidth,
    /// Scale compact
    Compact,
}
/// Floating-point width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatMode {
    /// IEEE 754 binary32 (`f32`)
    Binary32,
    /// IEEE 754 binary64 (`f64`)
    Binary64,
}
/// Bitmap metadata
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BitmapMeta {
    /// Underlying integer type
    pub repr: RustTypeId,
    /// Masks, specifying the meaning of the bits
    pub masks: Vec<BitmapMask>,
}
/// Bitmap mask
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BitmapMask {
    /// Symbolic name of the mask
    pub name: String,
    /// Mask value
    // while we can technically have masks with multiple bits set or intersecting masks, we currently only emit single-bit disjoint masks
    pub mask: u64,
}
/// Compact predicate. Just for documentation purposes
#[derive(Debug, Clone)]
pub struct Compact<T>(T);
// Match Norito's supported tuple arities. These are ordered codec fields,
// including their recursive types, rather than opaque tuple names.
macro_rules! impl_schema_tuple {
    ($($t:ident),+) => {
        impl<$($t: TypeId),+> TypeId for ($($t,)+) {
            fn id() -> String {
                format!("({})", [$($t::id()),+].join(", "))
            }
        }
        impl<$($t: IntoSchema),+> IntoSchema for ($($t,)+) {
            fn type_name() -> String {
                format!("({})", [$($t::type_name()),+].join(", "))
            }
            fn update_schema_map(map: &mut MetaMap) {
                if !map.contains_key::<Self>() {
                    map.insert::<Self>(Metadata::Tuple(UnnamedFieldsMeta {
                        types: vec![$(RustTypeId::of::<$t>()),+],
                    }));
                    $($t::update_schema_map(map);)+
                }
            }
        }
    };
}
impl_schema_tuple!(A, B);
impl_schema_tuple!(A, B, C);
impl_schema_tuple!(A, B, C, D);
impl_schema_tuple!(A, B, C, D, E);
impl_schema_tuple!(A, B, C, D, E, F);
impl_schema_tuple!(A, B, C, D, E, F, G);
impl_schema_tuple!(A, B, C, D, E, F, G, H);
impl_schema_tuple!(A, B, C, D, E, F, G, H, I);
impl_schema_tuple!(A, B, C, D, E, F, G, H, I, J);
impl_schema_tuple!(A, B, C, D, E, F, G, H, I, J, K);
impl_schema_tuple!(A, B, C, D, E, F, G, H, I, J, K, L);
// These types have a fixed schema name and no child types to register.
macro_rules! impl_leaf {
    ($ty:ty, $name:expr, $metadata:expr) => {
        impl TypeId for $ty {
            fn id() -> Ident {
                $name.to_owned()
            }
        }
        impl IntoSchema for $ty {
            fn type_name() -> Ident {
                Self::id()
            }
            fn update_schema_map(map: &mut MetaMap) {
                if !map.contains_key::<Self>() {
                    map.insert::<Self>($metadata);
                }
            }
        }
    };
}
impl_leaf!(
    (),
    "()",
    Metadata::Tuple(UnnamedFieldsMeta { types: vec![] })
);
impl_leaf!(String, "String", Metadata::String);
impl_leaf!(bool, "bool", Metadata::Bool);
impl_leaf!(f32, "f32", Metadata::Float(FloatMode::Binary32));
impl_leaf!(f64, "f64", Metadata::Float(FloatMode::Binary64));

// Compact integers are leaves. NonZero stores one reference to the fixed-width type.
macro_rules! impl_schema_int {
    ($($int:ty),+ $(,)?) => {$(
        impl_leaf!($int, stringify!($int), Metadata::Int(IntMode::FixedWidth));
        impl_leaf!(
            Compact<$int>,
            concat!("Compact<", stringify!($int), ">"),
            Metadata::Int(IntMode::Compact)
        );
        impl TypeId for NonZero<$int> {
            fn id() -> Ident {
                concat!("NonZero<", stringify!($int), ">").to_owned()
            }
        }
        impl IntoSchema for NonZero<$int> {
            fn type_name() -> Ident {
                Self::id()
            }
            fn update_schema_map(map: &mut MetaMap) {
                if !map.contains_key::<Self>() {
                    map.insert::<Self>(Metadata::Tuple(UnnamedFieldsMeta {
                        types: vec![RustTypeId::of::<$int>()],
                    }));
                    <$int>::update_schema_map(map);
                }
            }
        }
    )+};
}
impl_schema_int!(u8, u16, u32, u64, u128, i8, i16, i32, i64, i128);

impl<T: TypeId> TypeId for Box<T> {
    fn id() -> String {
        format!("Box<{}>", T::id())
    }
}
impl<T: IntoSchema> IntoSchema for Box<T> {
    fn type_name() -> String {
        T::type_name()
    }
    fn update_schema_map(map: &mut MetaMap) {
        map.register_transparent::<Self, T>();
    }
}
impl<T: TypeId> TypeId for Arc<T> {
    fn id() -> String {
        format!("Arc<{}>", T::id())
    }
}
impl<T: IntoSchema> IntoSchema for Arc<T> {
    fn type_name() -> String {
        T::type_name()
    }
    fn update_schema_map(map: &mut MetaMap) {
        map.register_transparent::<Self, T>();
    }
}
impl TypeId for Box<str> {
    fn id() -> String {
        "String".to_owned()
    }
}
impl IntoSchema for Box<str> {
    fn type_name() -> String {
        "String".to_owned()
    }
    fn update_schema_map(map: &mut MetaMap) {
        map.register_transparent::<Self, String>();
    }
}
// Format identifiers and public names separately for transparent arguments.
// Register the container before its children so recursive types terminate.
macro_rules! impl_container {
    ($container:ident<$($arg:ident),+>, $name:literal, $metadata:expr) => {
        impl<$($arg: TypeId),+> TypeId for $container<$($arg),+> {
            fn id() -> Ident {
                format!($name, $($arg::id()),+)
            }
        }
        impl<$($arg: IntoSchema),+> IntoSchema for $container<$($arg),+> {
            fn type_name() -> Ident {
                format!($name, $($arg::type_name()),+)
            }
            fn update_schema_map(map: &mut MetaMap) {
                if !map.contains_key::<Self>() {
                    map.insert::<Self>($metadata);
                    $($arg::update_schema_map(map);)+
                }
            }
        }
    };
}
impl_container!(
    Vec<T>,
    "Vec<{}>",
    Metadata::Vec(VecMeta {
        ty: RustTypeId::of::<T>(),
    })
);
impl_container!(
    BTreeSet<T>,
    "SortedVec<{}>",
    Metadata::Vec(VecMeta {
        ty: RustTypeId::of::<T>(),
    })
);
impl_container!(
    Option<T>,
    "Option<{}>",
    Metadata::Option(RustTypeId::of::<T>())
);
impl_container!(Result<T, E>, "Result<{}, {}>", Metadata::Result(ResultMeta {
    ok: RustTypeId::of::<T>(),
    err: RustTypeId::of::<E>(),
}));
impl_container!(BTreeMap<K, V>, "SortedMap<{}, {}>", Metadata::Map(MapMeta {
    key: RustTypeId::of::<K>(),
    value: RustTypeId::of::<V>(),
}));
impl_container!(
    RangeInclusive<T>,
    "RangeInclusive<{}>",
    Metadata::Tuple(UnnamedFieldsMeta {
        types: vec![RustTypeId::of::<T>(); 2],
    })
);
impl<T: TypeId, const L: usize> TypeId for [T; L] {
    fn id() -> String {
        format!("Array<{}, {}>", T::id(), L)
    }
}
impl<T: IntoSchema, const L: usize> IntoSchema for [T; L] {
    fn type_name() -> String {
        format!("Array<{}, {}>", T::type_name(), L)
    }
    fn update_schema_map(map: &mut MetaMap) {
        if !map.contains_key::<Self>() {
            map.insert::<Self>(Metadata::Array(ArrayMeta {
                ty: RustTypeId::of::<T>(),
                len: L as u128,
            }));
            T::update_schema_map(map);
        }
    }
}
pub mod prelude {
    //! Exports common types.
    pub use super::*;
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn transparent_wrappers_keep_independent_metadata() {
        let mut schema = Arc::<Box<str>>::schema();
        assert_eq!(schema.iter().count(), 3);
        assert_eq!(schema.get::<Box<str>>(), Some(&Metadata::String));
        assert_eq!(schema.get::<Arc<Box<str>>>(), Some(&Metadata::String));
        schema.insert::<String>(Metadata::Bool);
        Box::<str>::update_schema_map(&mut schema);
        Arc::<String>::update_schema_map(&mut schema);
        assert_eq!(schema.get::<Box<str>>(), Some(&Metadata::String));
        assert_eq!(schema.get::<Arc<String>>(), Some(&Metadata::Bool));
    }

    #[test]
    fn container_names_and_references_preserve_transparent_arguments() {
        type Container = BTreeMap<Arc<u8>, Result<Box<str>, Option<Compact<i16>>>>;
        let map = Container::schema();
        assert_eq!(
            Container::id(),
            "SortedMap<Arc<u8>, Result<String, Option<Compact<i16>>>>"
        );
        assert_eq!(
            Container::type_name(),
            "SortedMap<u8, Result<String, Option<Compact<i16>>>>"
        );
        assert_eq!(
            map.get::<Compact<i16>>(),
            Some(&Metadata::Int(IntMode::Compact))
        );
        assert!(!map.contains_key::<i16>());
        assert_eq!(NonZero::<i16>::id(), "NonZero<i16>");
        assert_eq!(
            NonZero::<i16>::schema().get::<i16>(),
            Some(&Metadata::Int(IntMode::FixedWidth))
        );
    }

    #[test]
    fn repeated_reference_slots_keep_their_order_and_context() {
        let map = RangeInclusive::<Box<u32>>::schema();
        let mut slots = Vec::new();
        map.get::<RangeInclusive<Box<u32>>>()
            .unwrap()
            .for_each_reference(|id, context| {
                slots.push((id, context.to_string()));
            });
        let target = RustTypeId::of::<Box<u32>>();
        assert_eq!(
            slots,
            [
                (target, "tuple field 0".into()),
                (target, "tuple field 1".into())
            ]
        );
    }

    #[test]
    fn entry_lookup_resolves_nested_references_in_the_current_map() {
        let mut schema = Vec::<Box<u8>>::schema();
        let Some(Metadata::Vec(vector)) = schema.get::<Vec<Box<u8>>>() else {
            panic!("vector schema");
        };
        let element = vector.ty;
        let entry = schema.get_entry(element).expect("registered element");
        assert_eq!(entry.type_id, "Box<u8>");
        assert_eq!(entry.type_name, "u8");
        assert_eq!(Some(&entry.metadata), schema.get::<Box<u8>>());
        assert!(schema.remove::<Box<u8>>());
        assert!(schema.get_entry(element).is_none());
        assert!(schema.get::<u8>().is_some());
    }

    #[test]
    fn insert_replaces_only_the_same_rust_type_and_evaluates_both_names_in_order() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);

        struct Key<const N: u8>;
        impl<const N: u8> TypeId for Key<N> {
            fn id() -> Ident {
                assert_eq!(CALLS.fetch_add(1, Ordering::Relaxed) % 2, 0);
                "shared-id".to_owned()
            }
        }
        impl<const N: u8> IntoSchema for Key<N> {
            fn type_name() -> Ident {
                assert_eq!(CALLS.fetch_add(1, Ordering::Relaxed) % 2, 1);
                "shared-name".to_owned()
            }

            fn update_schema_map(map: &mut MetaMap) {
                assert!(map.insert::<Self>(Metadata::Bool));
            }
        }

        let mut map = Key::<0>::schema();
        assert!(map.insert::<Key<1>>(Metadata::String));
        assert!(!map.insert::<Key<0>>(Metadata::Int(IntMode::FixedWidth)));
        assert_eq!(CALLS.load(Ordering::Relaxed), 6);
        assert_eq!(
            map.get::<Key<0>>(),
            Some(&Metadata::Int(IntMode::FixedWidth))
        );
        assert_eq!(map.get::<Key<1>>(), Some(&Metadata::String));
        assert_eq!(map.iter().count(), 2);
        for (_, entry) in map.iter() {
            assert_eq!(entry.type_id, "shared-id");
            assert_eq!(entry.type_name, "shared-name");
        }
    }
}
